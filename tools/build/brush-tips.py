#!/usr/bin/env python3
"""Draw the built-in image tips into assets/brushes/tips.

Pass tip names to redraw only those. Needs NumPy and Pillow. After a change,
refresh the chooser pictures with the ignored layer-core test
write_builtin_tip_previews.
"""
import sys
from pathlib import Path

import numpy as np
from PIL import Image

OUT = Path(__file__).resolve().parents[2] / "assets/brushes/tips"
LEVELS = 63
SIDE = 512
OVER = 2
TAU = 2 * np.pi


def grid(side):
    axis = (np.arange(side) + 0.5) / side * 2 - 1
    return np.meshgrid(axis, axis)


def smooth(low, high, value):
    t = np.clip((value - low) / (high - low), 0, 1)
    return t * t * (3 - 2 * t)


def blur(image, sigma_x, sigma_y=None):
    sigma_y = sigma_x if sigma_y is None else sigma_y
    fy = np.fft.fftfreq(image.shape[0])[:, None]
    fx = np.fft.rfftfreq(image.shape[1])[None, :]
    kernel = np.exp(-2 * np.pi**2 * ((fx * sigma_x) ** 2 + (fy * sigma_y) ** 2))
    return np.fft.irfft2(np.fft.rfft2(image) * kernel, s=image.shape)


def flat(image):
    ranks = np.argsort(np.argsort(image, axis=None))
    return (ranks / (image.size - 1)).reshape(image.shape)


def noise(rng, side, sigma_x, sigma_y=None):
    return flat(blur(rng.standard_normal((side, side)), sigma_x * side, (sigma_y or sigma_x) * side))


def drops(side, centres, radii, strength, edge=0.15, stretch=None, angle=None):
    out = np.zeros((side, side))
    for i, ((cx, cy), r, s) in enumerate(zip(centres, radii, strength)):
        k = 1.0 if stretch is None else stretch[i]
        a = 0.0 if angle is None else angle[i]
        reach = r * max(k, 1) * 1.5 + 3 / side
        x0, x1 = (int(np.clip((c + 1) / 2 * side, 0, side)) for c in (cx - reach, cx + reach))
        y0, y1 = (int(np.clip((c + 1) / 2 * side, 0, side)) for c in (cy - reach, cy + reach))
        if x1 <= x0 or y1 <= y0:
            continue
        x = (np.arange(x0, x1) + 0.5) / side * 2 - 1 - cx
        y = ((np.arange(y0, y1) + 0.5) / side * 2 - 1 - cy)[:, None]
        u, v = (x * np.cos(a) + y * np.sin(a)) / k, -x * np.sin(a) + y * np.cos(a)
        d = np.hypot(u, v)
        soft = max(r * edge, 1.2 / side)
        patch = s * (1 - smooth(r - soft, r + soft, d))
        out[y0:y1, x0:x1] = np.maximum(out[y0:y1, x0:x1], patch)
    return out


def shrink(image):
    side = image.shape[0] // OVER
    return image.reshape(side, OVER, side, OVER).mean(axis=(1, 3))


def border(side, width=0.04):
    x, y = grid(side)
    return 1 - smooth(1 - 2 * width, 1 - width, np.maximum(abs(x), abs(y)))


def split_lead(rng, n):
    x, y = grid(n)
    tooth = smooth(0.15, 0.65, noise(rng, n, 0.012))
    out = 0.14 * (1 - smooth(0.55, 0.95, np.hypot(x / 0.75, y) + 0.12 * (noise(rng, n, 0.05) - 0.5)))
    for cx, cy, core, r, s in [(-0.05, -0.54, 0.11, 0.32, 1.0), (0.12, 0.49, 0.1, 0.24, 0.8)]:
        d = np.hypot(x - cx, y - cy) + 0.08 * (noise(rng, n, 0.04) - 0.5)
        out = np.maximum(out, s * (1 - smooth(core, r, d)))
    return out * (0.4 + 0.6 * tooth)


def chisel(rng, n):
    x, y = grid(n)
    ragged = 0.03 * (noise(rng, n, 0.02) - 0.5)
    body = (1 - smooth(0.9, 0.94, abs(x) + ragged)) * (1 - smooth(0.80, 0.9, abs(y) + ragged))
    fibre = 0.6 * noise(rng, n, 0.022, 0.07) + 0.4 * noise(rng, n, 0.008, 0.028)
    return body * (0.3 + 0.7 * fibre ** 1.5)


def felt(rng, n):
    x, y = grid(n)
    d = np.hypot(x, y) + 0.03 * (noise(rng, n, 0.05) - 0.5)
    fibre = blur(np.tile(rng.random(64).repeat(n // 64), (n, 1)), 4)
    return (1 - smooth(0.86, 0.92, d)) * (0.94 + 0.06 * smooth(0.1, 0.9, fibre))


def brush_hairs(rng, n):
    count = 340
    r = np.sqrt(rng.random(count)) * 0.88
    a = rng.random(count) * TAU
    order = np.argsort(r)
    centres = np.stack([r * np.cos(a), r * np.sin(a)], 1)[order]
    radii = rng.uniform(0.022, 0.062, count)
    level = np.clip(1.12 - 0.5 * r[order] ** 2 - 0.5 * rng.random(count) ** 2, 0.15, 1)
    return drops(n, centres, radii, level, 0.5)


def paint_felt(rng, n):
    x, y = grid(n)
    d = (abs(x) ** 3.2 + abs(y) ** 3.2) ** (1 / 3.2)
    d = d + 0.07 * (noise(rng, n, 0.035) - 0.5) + 0.03 * (noise(rng, n, 0.01) - 0.5)
    across = np.linspace(-1, 1, 76)
    lane = rng.random(76)
    dry = smooth(0.1, 0.75, lane + 0.45 * (1 - abs(across) ** 2))
    lanes = np.interp(x[0], across, 0.25 + 0.75 * dry)
    return (1 - smooth(0.85, 0.91, d)) * lanes * (0.9 + 0.1 * noise(rng, n, 0.01, 0.05))


def streaks(rng, x, count, low, start, end):
    return low + (1 - low) * smooth(start, end, np.interp(x[0], np.linspace(-1, 1, count), rng.random(count)))


def soot(rng, n):
    x, y = grid(n)
    drag = streaks(rng, x, 64, 0.25, 0.1, 0.9) * streaks(rng, x, 14, 0.5, 0.2, 0.8)
    ragged = 0.4 * (noise(rng, n, 0.07) - 0.5) + 0.12 * (noise(rng, n, 0.015) - 0.5)
    body = (1 - smooth(0.5, 0.95, abs(x) + ragged)) * (1 - smooth(0.25, 0.62, abs(y) + ragged))
    return body * drag * border(n)


def powder(rng, n):
    x, y = grid(n)
    clump = 0.65 * noise(rng, n, 0.07) + 0.35 * noise(rng, n, 0.0245)
    ragged = 0.34 * (noise(rng, n, 0.06) - 0.5) + 0.12 * (noise(rng, n, 0.018) - 0.5)
    body = (1 - smooth(0.8, 0.86, abs(x) + ragged)) * (1 - smooth(0.54, 0.66, abs(y) + ragged))
    return body * (0.12 + 0.88 * smooth(0.38, 0.6, clump)) * border(n)


def wax(rng, n):
    x, y = grid(n)
    edge = 0.12 * (noise(rng, n, 0.045) - 0.5) + 0.05 * (noise(rng, n, 0.012) - 0.5)
    d = np.hypot(x, y)
    body = 1 - smooth(0.80, 0.9, d + edge)
    furrow = noise(rng, n, 0.22, 0.02)
    return body * (0.5 + 0.5 * smooth(0.15, 0.7, furrow))


def rag(rng, n):
    x, y = grid(n)
    d = np.hypot(x, y)
    cloud = noise(rng, n, 0.045)
    speck = noise(rng, n, 0.013)
    cover = smooth(0.42, 0.56, 0.6 * cloud + 0.4 * speck + 0.22 - 0.42 * d**2)
    return cover * (1 - smooth(0.8, 0.95, d + 0.2 * (cloud - 0.5)))


def spray(rng, n):
    count = 1300
    x, y = rng.normal(0, 0.4, (2, count))
    r = np.hypot(x, y)
    keep = r < 0.95
    x, y, r = x[keep], y[keep], r[keep]
    radii = rng.lognormal(-4.95, 0.45, len(r)).clip(0.004, 0.024)
    level = rng.uniform(0.35, 1.0, len(r))
    return drops(n, np.stack([x, y], 1), radii, level, 0.35)


def splash(rng, n):
    centres, radii, stretch, angle, level = [], [], [], [], []
    for size, count in [(0.12, 1), (0.08, 2), (0.05, 5), (0.028, 12), (0.014, 20)]:
        for _ in range(count):
            for _ in range(200):
                c = np.clip(rng.normal(0, 0.36, 2) * (1.15, 0.85), -0.8, 0.8)
                rad = size * rng.uniform(0.75, 1.25)
                if all(np.hypot(*(c - o)) > (rad + q) * 1.25 for o, q in zip(centres, radii)):
                    break
            centres.append(c)
            radii.append(rad)
            fleck = rng.random() < 0.25 and size < 0.06
            stretch.append(rng.uniform(1.6, 3.0) if fleck else rng.uniform(1.0, 1.12))
            angle.append(rng.random() * TAU)
            level.append(rng.uniform(0.85, 1.0))
    radii = [r / np.sqrt(k) for r, k in zip(radii, stretch)]
    return drops(n, centres, radii, level, 0.12, stretch, angle)


def flat_bristles(rng, n, count, depth, gap, thick, splay=0.0, length=2.4):
    out = np.zeros((n, n))
    across = np.linspace(-0.93, 0.93, count) + rng.normal(0, 0.012, count)
    load = np.interp(across, np.linspace(-1, 1, 15), rng.uniform(1 - gap, 1.0, 15))
    load *= rng.uniform(1 - 0.75 * gap, 1.0, count)
    for layer in range(3):
        y = rng.uniform(-depth, depth, count) * (1 - 0.35 * np.abs(across) ** 4)
        r = rng.uniform(0.6, 1.25, count) * thick
        x = np.clip(across + rng.normal(0, 0.008 + splay, count), -0.95, 0.95)
        out = np.maximum(out, drops(n, np.stack([x, y], 1), r, load * rng.uniform(0.7, 1, count), 0.45,
                                    np.full(count, length), np.full(count, TAU / 4) + rng.normal(0, 0.12, count)))
    return np.clip(out, 0, 1)


def bright(rng, n):
    return flat_bristles(rng, n, 62, 0.42, 0.75, 0.02)


def gouache(rng, n):
    x, y = grid(n)
    lanes = smooth(0.08, 0.5, np.interp(x[0], np.linspace(-1, 1, 110), rng.random(110)))
    swell = 0.5 + 0.12 * (np.interp(x[0], np.linspace(-1, 1, 60), rng.random(60)) - 0.5)
    ragged = abs(y) + 0.08 * (noise(rng, n, 0.015) - 0.5)
    body = (1 - smooth(0.9, 0.95, abs(x))) * (1 - smooth(swell - 0.05, swell + 0.05, ragged))
    return body * (0.06 + 0.94 * lanes)


def hog(rng, n):
    return flat_bristles(rng, n, 44, 0.5, 0.95, 0.027, 0.01)


def mongoose(rng, n):
    return flat_bristles(rng, n, 130, 0.36, 0.6, 0.013, length=5.0)


def round_bristles(rng, n):
    count = 230
    r = np.sqrt(rng.random(count)) * 0.9
    a = rng.random(count) * TAU
    clump = noise(rng, n, 0.07)
    centres = np.stack([r * np.cos(a), r * np.sin(a)], 1)
    ij = ((centres + 1) / 2 * n).astype(int).clip(0, n - 1)
    level = (0.25 + 0.75 * smooth(0.2, 0.7, clump[ij[:, 1], ij[:, 0]])) * rng.uniform(0.55, 1, count)
    return drops(n, centres, rng.uniform(0.02, 0.05, count), level, 0.5)


def knife(rng, n):
    x, y = grid(n)
    lanes = np.interp(x[0], np.linspace(-1, 1, 46), rng.random(46))
    skips = 0.02 + 0.98 * smooth(0.16, 0.4, lanes)
    edge = 0.3 + 0.2 * np.interp(x[0], np.linspace(-1, 1, 24), rng.random(24))
    body = (1 - smooth(0.91, 0.95, abs(x))) * (1 - smooth(edge - 0.08, edge + 0.04, abs(y)))
    return body * skips * (0.6 + 0.4 * noise(rng, n, 0.02, 0.06))


def dab(rng, n):
    count = 260
    r = np.sqrt(rng.random(count)) * 0.82
    a = rng.random(count) * TAU
    lanes = np.interp(r * np.cos(a), np.linspace(-1, 1, 28), 0.12 + 0.88 * rng.random(28))
    centres = np.stack([r * np.cos(a), r * np.sin(a) * 0.8], 1)
    return drops(n, centres, rng.uniform(0.035, 0.085, count), lanes, 0.6)


def cloth(rng, n):
    x, y = grid(n)
    d = np.hypot(x, y)
    fold = noise(rng, n, 0.06)
    warp = blur(rng.random((n, n)), 2, n * 0.1)
    slack = 1.6 * (noise(rng, n, 0.12) - 0.5)
    thread = 0.5 + 0.5 * np.maximum(np.cos(x * 40 + slack), 0.55 * np.cos(y * 31 + 2 * slack))
    body = 1 - smooth(0.86, 0.9, d + 0.14 * (noise(rng, n, 0.08) - 0.5))
    press = 1 - smooth(0.62, 0.92, d + 0.3 * (fold - 0.5))
    return body * (0.3 + 0.7 * press * smooth(0.4, 0.9, 0.62 * thread + 0.45 * fold - 0.1 + 0.2 * (flat(warp) - 0.5)))


def comb(rng, n):
    x, y = grid(n)
    teeth = streaks(rng, x, 72, 0, 0.45, 0.65) * streaks(rng, x, 13, 0.6, 0, 1) * (1 - smooth(0.82, 0.97, abs(x)))
    reach = 0.85 * streaks(rng, x, 64, 0.6, 0, 1)
    block = x**6 + y**6 < 1
    return block * (0.28 + 0.72 * teeth * (1 - smooth(reach - 0.1, reach + 0.1, abs(y))))


def dry_bristle(rng, n):
    return flat_bristles(rng, n, 34, 0.3, 0.9, 0.03, 0.02)


def loaded_bristles(rng, n):
    x, y = grid(n)
    hairs = np.interp(x[0], np.linspace(-1, 1, 120), rng.random(120))
    lanes = np.maximum(0.12 + 0.88 * smooth(0.1, 0.9, hairs), smooth(0.8, 0.86, abs(x[0])))
    centres = np.linspace(-0.7, 0.7, 5) + rng.uniform(-0.45, 0.45, 5) * 0.28
    for centre, width in zip(centres, rng.uniform(0.016, 0.034, 5)):
        lanes = lanes * smooth(width * 0.7, width * 1.2, abs(x[0] - centre))
    ragged = 0.05 * (np.interp(x[0], np.linspace(-1, 1, 80), rng.random(80)) - 0.5)
    reach = 0.5 * np.sqrt(np.clip(1 - (x / 0.95) ** 2, 0, 1)) + ragged
    return (1 - smooth(-0.03, 0.03, abs(y) - reach)) * (1 - smooth(0.915, 0.93, abs(x))) * lanes


TIPS = {
    "split-lead": split_lead, "chisel-felt": chisel, "bullet-felt": felt, "ink-hairs": brush_hairs,
    "paint-felt": paint_felt, "soot": soot, "powder-cake": powder, "wax-stick": wax, "scumble-rag": rag,
    "spray-mist": spray, "paint-drops": splash, "bright-bristles": bright, "gouache-flat": gouache,
    "hog-bristles": hog, "soft-flat": mongoose, "round-bristles": round_bristles, "knife-edge": knife,
    "small-dab": dab, "cloth-pad": cloth, "dry-bristles": dry_bristle,
    "loaded-bristles": loaded_bristles, "smear-comb": comb,
}


def main():
    for name in sys.argv[1:] or TIPS:
        rng = np.random.default_rng(list(name.encode()))
        image = np.clip(shrink(TIPS[name](rng, SIDE * OVER)), 0, 1)
        levels = np.round(image / image.max() * LEVELS) / LEVELS
        Image.fromarray(np.round(levels * 255).astype(np.uint8)).save(OUT / f"{name}.png", optimize=True)


main()
