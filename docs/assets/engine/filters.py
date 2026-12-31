import math

import numpy as np

from kit import Svg, paint

WIDTH = 880


def curve(xs, ys):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in zip(xs, ys))


def tile(s, x, y, size, tone='mid'):
    s.rect(x, y, size, size, tone, 7)


def fusion():
    s = Svg(WIDTH, 372, 'Fusing a chain', 'Three color filters share one dispatch, a blur takes two passes, then two more filters share one. Inside a dispatch one color passes through each filter and a mix.')
    s.rect(0, 0, WIDTH, 116)
    s.head(20, 34, 'Passes')
    runs = ((('Exposure', 'Vibrance', 'Posterize'), 84), (('Blur x',), 66), (('Blur y',), 66), (('Curves', 'Invert'), 66))
    texture, top = 26, 58
    total = texture * (len(runs) + 1) + sum(len(names) * w for names, w in runs)
    gap = (840 - total) / (2 * len(runs))
    x = 20
    for names, w in runs:
        tile(s, x, top + 5, texture)
        s.arrow(f'M{x + texture + 4:.1f} {top + 18}H{x + texture + gap - 4:.1f}')
        x += texture + gap
        fused = len(names) > 1
        s.rect(x, top, len(names) * w, 36, 'select' if fused else 'well', 10)
        for index, name in enumerate(names):
            s.text(x + (index + .5) * w, top + 23, name, 14, 'ink', 600, 'middle')
        x += len(names) * w
        s.arrow(f'M{x + 4:.1f} {top + 18}H{x + gap - 4:.1f}')
        x += gap
    tile(s, x, top + 5, texture)

    base = 136
    s.rect(0, base, WIDTH, 236)
    s.head(20, base + 34, 'One pixel')
    s.math(860, base + 34, '*c* ← mix(*c*, *f*(*c*), *o* · *m*)', 17, 'end')
    wire, box_top, strip = base + 104, base + 128, base + 194
    tile(s, 20, wire - 13, texture)
    tile(s, 834, wire - 13, texture)
    record, start, pitch = 22, 64, 246
    s.path(f'M50 {wire}H824', 'accent', width=3, end='accent')
    for index, (name, values, masked) in enumerate((('Exposure', 3, False), ('Vibrance', 3, True), ('Posterize', 1, False))):
        left = start + index * pitch
        mixer = left + 212
        s.path(f'M{left} {wire}C{left + 34} {wire} {left + 16} {box_top + 18} {left + 56} {box_top + 18}', 'accent', width=3)
        s.path(f'M{left + 162} {box_top + 18}C{left + 190} {box_top + 18} {mixer - 8} {wire + 40} {mixer} {wire + 20}', 'accent', width=3)
        s.rect(left + 56, box_top, 106, 36, 'select', 10)
        s.text(left + 109, box_top + 23, name, 14, 'ink', 600, 'middle')
        s.dot(mixer, wire, 20, 'accent')
        s.text(mixer, wire + 5, 'mix', 14, 'on', 700, 'middle')
        if masked:
            s.rect(mixer - 13, base + 28, 26, 26, 'graphite', 7)
            s.dot(mixer, base + 41, 8, 'on')
            s.math(mixer - 24, base + 47, '*m*', 16, 'end')
            s.arrow(f'M{mixer} {base + 58}V{wire - 24}')
        for place in range(6 + values):
            tone = 'mid' if place == 4 else 'accent' if place > 5 else 'well'
            s.rect(left + place * record + 1, strip, record - 2, 24, tone, 5)
        s.math(left + 4.5 * record, strip + 17, '*o*', 15, 'middle')
        middle = left + (6 + values / 2) * record
        s.arrow(f'M{middle:.1f} {strip - 4}V{box_top + 42}')
    s.save('filters-fusion.svg')


def regions():
    s = Svg(WIDTH, 304, 'Planning regions', 'A requested tile widens on its way down to the layer, and a dab widens on its way up to the screen. A two-pass blur needs a taller region, then a wider one.')
    s.rect(0, 0, 580, 304)
    stages = (('Crystallize', math.ceil(2.125 * 32) + 3), ('Curves', 0), ('Blur', 60))
    top, step, scale = 66, 66, .37
    levels = [top + index * step for index in range(4)]
    middle = 290
    for index, (name, reach) in enumerate(stages):
        y = levels[index] + step / 2
        s.text(middle, y + 1, name, 15, 'ink', 600, 'middle')
        s.text(middle, y + 19, f'+{reach}' if reach else '0', 14, 'soft', 400, 'middle')
    s.text(middle, levels[0] - 18, 'Screen', 14, 'soft', anchor='middle')
    s.text(middle, levels[3] + 26, 'Layer', 14, 'soft', anchor='middle')
    s.head(20, 34, 'Request')
    s.head(392, 34, 'Damage')
    edge = 204
    request = [(120 - 128 * scale, 120 + 128 * scale)]
    for _, reach in stages:
        low, high = request[-1]
        request.append((low - reach * scale, min(high + reach * scale, edge)))
    damage = [(458 - 45 * scale, 458 + 45 * scale)]
    for _, reach in reversed(stages):
        low, high = damage[-1]
        damage.append((low - reach * scale, high + reach * scale))
    damage.reverse()
    for spans, tone, soft in ((request, 'accent', 'select'), (damage, 'hot', 'warm')):
        outline = [f'{low:.1f} {y}' for (low, _), y in zip(spans, levels)] + [f'{high:.1f} {y}' for (_, high), y in reversed(list(zip(spans, levels)))]
        s.path('M' + 'L'.join(outline) + 'Z', 'none', soft, 0)
        for (low, high), y in zip(spans, levels):
            s.path(f'M{low:.1f} {y}H{high:.1f}', tone, width=5)
    s.path(f'M{edge} {levels[1] + 20}V{levels[3] + 24}', 'mid', width=1.5, dash='4 5')
    s.arrow(f'M120 {levels[0] + 14}V{levels[3] - 14}', 'accent')
    s.arrow(f'M458 {levels[3] - 14}V{levels[0] + 14}', 'hot')

    s.rect(600, 0, 280, 304)
    s.head(620, 34, 'Blur', 'σ = 20')
    unit = .58
    output, reach = 256 * unit, 60 * unit
    left, up = 600 + (280 - output - 2 * reach) / 2, 60
    s.rect(left, up, output + 2 * reach, output + 2 * reach, 'well', 10)
    s.rect(left + reach, up, output, output + 2 * reach, 'select', 10)
    s.rect(left + reach, up + reach, output, output, 'accent', 10)
    s.text(740, up + reach + output / 2 + 5, 'output', 15, 'on', 600, 'middle')
    s.text(740, up + reach / 2 + 5, 'scratch', 14, 'ink', 400, 'middle')
    s.add(f'<text transform="translate({left + reach / 2 + 5:.1f} {up + reach + output / 2:.1f}) rotate(-90)" font-size="14" text-anchor="middle" {paint("ink")}>input</text>')
    s.math(left + output + 1.5 * reach, up + reach + output / 2 + 5, '3σ', 15, 'middle')
    s.math(740, up + output + 1.5 * reach + 5, '3σ', 15, 'middle')
    s.save('filters-regions.svg')


FLOOR, SIGMA, SPACING = -24.0, 1.5, .5
KERNEL = np.array([1, 4, 6, 4, 1]) / 16


def halve(line):
    size = (len(line) + 1) // 2
    taps = np.clip(np.arange(size)[:, None] * 2 + np.arange(5) - 2, 0, len(line) - 1)
    return line[taps] @ KERNEL


def widen(line, size):
    position = np.clip(np.arange(size) * .5, 0, len(line) - 1)
    low = np.floor(position).astype(int)
    return line[low] * (1 - position + low) + line[np.minimum(low + 1, len(line) - 1)] * (position - low)


def pyramid(line):
    levels = [line]
    while len(levels[-1]) > 1:
        levels.append(halve(levels[-1]))
    return levels


def remap(difference):
    d = difference / SIGMA
    return SIGMA * d / (1 + np.abs(d))


def illumination(line):
    low, high = line.min(), line.max()
    intervals = max(1, math.ceil((high - low) / SPACING))
    step = (high - low) / intervals
    original = pyramid(line)
    detail = [np.zeros_like(level) for level in original]
    for index in range(intervals + 1):
        mapped = pyramid(remap(line - (low + index * step)))
        for level in range(len(original) - 1):
            place = np.clip((original[level] - low) / step, 0, intervals)
            weight = np.maximum(1 - np.abs(place - index), 0)
            detail[level] += weight * (mapped[level] - widen(mapped[level + 1], len(mapped[level])))
    result = detail[-1]
    for level in reversed(range(len(original) - 1)):
        result = detail[level] + widen(result, len(detail[level]))
    return line - result, intervals


def smoothstep(low, high, value):
    t = np.clip((value - low) / (high - low), 0, 1)
    return t * t * (3 - 2 * t)


def laplacian():
    size = 768
    x = np.arange(size)
    middle = math.log2(.18)
    base = np.where(x < 400, middle - 4.6 + 1.0 * x / 400, middle + 1.4 - .5 * (x - 400) / 368)
    texture = .34 * np.sin(x / 7.0) * np.sin(x / 61.0 + .6) + .13 * np.sin(x / 2.9 + 1)
    line = base + texture
    light, intervals = illumination(line)
    lifted = line + 2 * (1 - smoothstep(middle - 4, middle, light))
    s = Svg(WIDTH, 316, 'Local Laplacian', 'Log luminance with fine texture crosses a hard edge. Its illumination drops the texture and keeps the edge. Lifting the shadows moves the dark side up with its texture intact.')
    s.rect(0, 0, 580, 316)
    s.head(20, 34, 'Brightness', 'stops')
    left, right, low, high, top, bottom = 58, 498, middle - 5.4, middle + 2.4, 54, 292
    px = left + (right - left) * x / (size - 1)

    def py(value):
        return bottom - (bottom - top) * (value - low) / (high - low)

    for stop in range(-5, 3):
        y = py(middle + stop)
        s.path(f'M{left} {y:.1f}H{right}', 'pale', width=1)
        if stop % 2 == 0:
            s.text(left - 10, y + 5, f'{stop:+d}'.replace('-', '−') if stop else '0', 14, 'soft', anchor='end')
    s.path(curve(px, py(line)), 'mid', width=2)
    s.path(curve(px[:400], py(lifted[:400])), 'hot', width=2)
    s.path(curve(px, py(light)), 'accent', width=3)
    s.math(right + 12, py(line[-40:].mean()) + 5, '*l*', 17)
    s.math(right + 12, py(light[-1]) + 5, '*b*', 17)
    s.math(left + 118, py(lifted[205]) - 26, '*l* + Δ', 17, 'middle')
    s.math(left + 118, py(line[205]) + 44, '*l*', 17, 'middle')
    s.rect(600, 0, 280, 316)
    s.head(620, 34, 'Remap')
    cx, cy, unit = 740, 180, 26
    s.path(f'M{cx - 4 * unit} {cy}H{cx + 4 * unit}', 'mid', width=1.5)
    s.path(f'M{cx} {cy - 4 * unit}V{cy + 4 * unit}', 'mid', width=1.5)
    for sign in (-1, 1):
        s.path(f'M{cx - 4 * unit} {cy - sign * SIGMA * unit}H{cx + 4 * unit}', 'soft', width=1.5, dash='4 5')
    s.path(f'M{cx - 2.6 * unit} {cy + 2.6 * unit}L{cx + 2.6 * unit} {cy - 2.6 * unit}', 'pale', width=2)
    d = np.linspace(-4, 4, 161)
    s.path(curve(cx + d * unit, cy - remap(d) * unit), 'accent', width=3)
    s.math(cx + 4 * unit, cy + 20, '*l* − *g*', 15, 'end')
    s.math(cx - 10, cy - 4 * unit + 10, '*r*', 16, 'end')
    s.text(cx - 4 * unit, cy - SIGMA * unit - 8, '+1.5', 14)
    s.text(cx + 4 * unit, cy + SIGMA * unit + 20, '−1.5', 14, anchor='end')
    s.save('filters-laplacian.svg')
    return intervals, float(line[405:].mean() - line[:395].mean()), float(light[405:].mean() - light[:395].mean()), float(light[401] - light[398]), float(base[401] - base[398])


MASK = 0xffffffff


def cell_hash(value):
    v = (value * 747796405 + 2891336453) & MASK
    v = (((v >> ((v >> 28) + 4)) ^ v) * 277803737) & MASK
    return ((v >> 22) ^ v) & MASK


def cell_key(x, y, seed):
    return cell_hash((x & MASK) ^ cell_hash((y & MASK) ^ cell_hash(seed)))


def site(x, y):
    key = cell_key(x, y, 0)
    jitter = [(cell_hash(key ^ salt) >> 8) / 16777216 for salt in (0x243f6a88, 0x85a308d3)]
    return x + .25 + jitter[0] * .5, y + .25 + jitter[1] * .5


def nearer(polygon, own, other):
    nx, ny = other[0] - own[0], other[1] - own[1]
    limit = (other[0] ** 2 + other[1] ** 2 - own[0] ** 2 - own[1] ** 2) / 2
    kept = []
    for a, b in zip(polygon, polygon[1:] + polygon[:1]):
        da, db = a[0] * nx + a[1] * ny - limit, b[0] * nx + b[1] * ny - limit
        if da <= 0:
            kept.append(a)
        if da * db < 0:
            t = da / (da - db)
            kept.append((a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t))
    return kept


def dot_area(spot):
    r2 = max(2 * spot if spot < .5 else 2 * (1 - spot), 0)
    r = math.sqrt(r2)
    c = min(max(.70710678 / max(r, 1e-6), -1), 1)
    full = math.pi * r2
    half = (full if r2 <= .5 else full - 4 * (r2 * math.acos(c) - .70710678 * math.sqrt(max(r2 - .5, 0)))) * .25
    return half if spot >= .5 else 1 - half


def tone_threshold(px, py, size, angle):
    m, n = round(size * math.cos(angle)), round(size * math.sin(angle))
    cell = m * m + n * n
    u = (((px * m + py * n) % cell - .35 * m - .20 * n) / cell) % 1
    v = (((py * m - px * n) % cell - .20 * m + .35 * n) / cell) % 1
    cu, cv = abs(2 * u - 1), abs(2 * v - 1)
    spot = 1 - (cu * cu + cv * cv) / 2 if cu + cv <= 1 else ((1 - cu) ** 2 + (1 - cv) ** 2) / 2
    return dot_area(spot)


def patterns():
    s = Svg(WIDTH, 304, 'Three pattern filters', 'Crystallize finds the nearest site among nine cells. Painterly weighs four sample blocks by variance. Screentone gives each pixel in a dot its own threshold.')
    for card, name in enumerate(('Crystallize', 'Painterly', 'Screentone')):
        s.rect(card * 300, 0, 280, 304)
        s.head(card * 300 + 20, 34, name)
    side, left, top, origin = 46, 25, 54, (3, 5)
    s.add(f'<clipPath id="field"><rect x="{left}" y="{top}" width="{5 * side}" height="{5 * side}" rx="12"/></clipPath><g clip-path="url(#field)">')
    sites = {(x, y): site(x + origin[0], y + origin[1]) for x in range(-2, 7) for y in range(-2, 7)}
    point = (origin[0] + 2.1, origin[1] + 2.12)
    winner = min(sites, key=lambda at: math.dist(sites[at], point))
    assert max(abs(winner[0] - 2), abs(winner[1] - 2)) <= 1

    def place(p):
        return left + (p[0] - origin[0]) * side, top + (p[1] - origin[1]) * side

    for at, own in sites.items():
        polygon = [(own[0] - 4, own[1] - 4), (own[0] + 4, own[1] - 4), (own[0] + 4, own[1] + 4), (own[0] - 4, own[1] + 4)]
        for other, position in sites.items():
            if other != at:
                polygon = nearer(polygon, own, position)
        d = 'M' + 'L'.join('{:.1f} {:.1f}'.format(*place(p)) for p in polygon) + 'Z'
        s.path(d, 'card', 'select' if at == winner else 'well', 2.5)
    for at, own in sites.items():
        near = max(abs(at[0] - 2), abs(at[1] - 2)) <= 1
        x, y = place((origin[0] + at[0] + .25, origin[1] + at[1] + .25))
        s.rect(x, y, side / 2, side / 2, 'none', 4, 'accent' if near else 'mid', 1.5)
        s.dot(*place(own), 3.5, 'accent' if near else 'mid')
    cx, cy = place(point)
    s.path(f'M{cx:.1f} {cy:.1f}L{place(sites[winner])[0]:.1f} {place(sites[winner])[1]:.1f}', 'hot', width=2.5)
    s.add(f'<circle cx="{cx:.1f}" cy="{cy:.1f}" r="{.75 * math.sqrt(2) * side:.1f}" {paint("none", "hot")} stroke-width="2"/>')
    s.dot(cx, cy, 5, 'hot')
    s.add('</g>')

    left, top, spacing = 340, 74, 48
    radius = 2 * spacing
    center = (left + radius, top + radius)

    def bright(px, py):
        return (px - center[0]) * .82 + (py - center[1]) * .57 > 30

    s.add(f'<clipPath id="patch"><rect x="326" y="54" width="228" height="230" rx="12"/></clipPath><g clip-path="url(#patch)">')
    s.rect(326, 54, 228, 230, 'mid', 0)
    nx, ny, shift = .82, .57, 30
    corner = [(326, 54), (554, 54), (554, 284), (326, 284)]
    far = [p for p in nearer([(float(a), float(b)) for a, b in corner], (center[0] + nx * 1000, center[1] + ny * 1000),
                             (center[0] + nx * (2 * shift / (nx * nx + ny * ny) - 1000), center[1] + ny * (2 * shift / (nx * nx + ny * ny) - 1000)))]
    s.path('M' + 'L'.join(f'{a:.1f} {b:.1f}' for a, b in far) + 'Z', 'none', 'paper', 0)
    s.add('</g>')
    variances = {}
    for sy in (-1, 1):
        for sx in (-1, 1):
            values = [1. if bright(center[0] + sx * i * spacing, center[1] + sy * j * spacing) else .55 for i in range(3) for j in range(3)]
            variances[sx, sy] = 3 * np.var(values)
    weights = {key: (value + 1e-6) ** -4 for key, value in variances.items()}
    total = sum(weights.values())
    for sy in range(-2, 3):
        for sx in range(-2, 3):
            s.dot(center[0] + sx * spacing, center[1] + sy * spacing, 4, 'graphite')
    for (sx, sy), weight in weights.items():
        x0, y0 = center[0] + min(sx, 0) * radius, center[1] + min(sy, 0) * radius
        share = weight / total
        if share < .5:
            s.rect(x0 - 8, y0 - 8, radius + 16, radius + 16, 'none', 12, 'graphite', 1.5)
    for (sx, sy), weight in weights.items():
        x0, y0 = center[0] + min(sx, 0) * radius, center[1] + min(sy, 0) * radius
        if weight / total > .5:
            s.rect(x0 - 11, y0 - 11, radius + 22, radius + 22, 'none', 14, 'accent', 3.5)
    s.dot(*center, 7, 'hot')

    pixel, count, left, top, size, angle = 9, 25, 627, 57, 8, math.radians(45)
    s.rect(left, top, pixel * count, pixel * count, 'paper', 4)
    for y in range(count):
        run = None
        for x in range(count + 1):
            dark = .72 if x * .9 + y * .45 > 19 else .22
            ink = x < count and tone_threshold(x, y, size, angle) < dark
            if ink and run is None:
                run = x
            if not ink and run is not None:
                s.add(f'<rect x="{left + run * pixel}" y="{top + y * pixel}" width="{(x - run) * pixel}" height="{pixel + .3}" {paint("graphite")}/>')
                run = None
    ends = [((19 - .45 * y) / .9, y) for y in (0, count)]
    s.path('M' + 'L'.join(f'{left + min(x, count) * pixel:.1f} {top + y * pixel:.1f}' for x, y in ends), 'hot', width=2.5)
    s.save('filters-patterns.svg')
    return {key: round(value / total, 5) for key, value in weights.items()}, {k: float(v) for k, v in variances.items()}


CAP, UNIT = 1 << 20, 1 << 16


class Allowance:
    def __init__(self):
        self.taps, self.floor, self.resume = CAP, None, 0

    def observe(self, taps, ms, interval):
        if taps <= UNIT:
            if self.floor is None:
                self.taps, self.resume = max(self.taps, self.resume), 0
            self.floor = ms
        elif self.floor is not None and ms < self.floor:
            self.floor = None
        if ms <= interval + (self.floor or 0):
            self.taps = min(self.taps + min(CAP // 8, self.taps), CAP)
            return False
        if self.floor is not None:
            self.taps = max(self.taps // 2, UNIT)
        else:
            self.resume, self.taps = self.taps, UNIT
        return True


def pacing():
    s = Svg(WIDTH, 284, 'Work per frame', 'The allowance of texels per frame halves after a late frame and climbs back by an eighth. Exact pages are filled in order of distance from the view center.')
    s.rect(0, 0, 580, 284)
    s.head(20, 34, 'While the pen moves')
    interval, chunk, granted = 1000 / 120, Allowance(), []
    for frame in range(20):
        cost = 12.0 if frame < 14 else 5.0
        taps = chunk.taps
        ms = 2.5 + cost * taps / CAP
        granted.append((taps, chunk.observe(taps, ms, interval)))
    left, bottom, height, pitch = 62, 256, 186, 25
    for part, name in ((1, '2<tspan dy="-5" font-size="11">20</tspan>'), (.5, '2<tspan dy="-5" font-size="11">19</tspan>'), (0, '0')):
        y = bottom - height * part
        s.path(f'M{left} {y}H{left + pitch * len(granted)}', 'pale', width=1)
        s.text(left - 10, y + 5, name, 14, 'soft', anchor='end')
    for index, (taps, late) in enumerate(granted):
        tall = height * taps / CAP
        s.rect(left + index * pitch + 3, bottom - tall, pitch - 6, tall, 'hot' if late else 'accent', 5)
    s.rect(600, 0, 280, 284)
    s.head(620, 34, 'At rest')
    columns, rows, cell, left, top = 6, 5, 40, 620, 60
    view = (3.3, 2.4)
    order = sorted(((x, y) for y in range(rows) for x in range(columns)), key=lambda at: (at[0] + .5 - view[0]) ** 2 + (at[1] + .5 - view[1]) ** 2)
    for rank, (x, y) in enumerate(order, 1):
        done, current = rank <= 7, rank in (8, 9)
        s.rect(left + x * cell + 2, top + y * cell + 2, cell - 4, cell - 4, 'accent' if done else 'select' if current else 'well', 8)
        s.text(left + (x + .5) * cell, top + (y + .5) * cell + 5, str(rank), 14, 'on' if done else 'ink', 600, 'middle')
    s.save('filters-pacing.svg')
    return [(round(taps / CAP, 3), late) for taps, late in granted]


fusion()
regions()
print(laplacian())
print(patterns())
print(pacing())
