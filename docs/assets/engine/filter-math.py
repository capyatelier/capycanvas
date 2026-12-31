import math

import numpy as np

from kit import THEMES, Svg, paint

WIDTH, CARD_WIDTH = 880, 280
STEP_X, STEP_Y, STEP_SEED = 1664525, 1013904223, 747796405
MASK = np.uint64(0xffffffff)


def smoothstep(low, high, value):
    t = np.clip((value - low) / (high - low), 0, 1)
    return t * t * (3 - 2 * t)


def mix(a, b, t):
    return a + (b - a) * t


def fract(value):
    return value - np.floor(value)


def cell_number(x, y, seed):
    column, row = (np.floor(v).astype(np.int64).astype(np.uint64) & MASK for v in (np.asarray(x, float), np.asarray(y, float)))
    return (column * np.uint64(STEP_X) + row * np.uint64(STEP_Y) + np.uint64(seed * STEP_SEED)) & MASK


def scramble(number):
    h = ((number ^ (number >> np.uint64(15))) * np.uint64(2246822519)) & MASK
    return h ^ (h >> np.uint64(13))


def random(x, y, seed):
    return scramble(cell_number(x, y, seed)) / 4294967295


def random_pair(number):
    v = scramble(number)
    return np.stack([(v >> np.uint64(16)) / 65535, (v & np.uint64(65535)) / 65535])


def interpolate(x, y, seed, value):
    tx, ty = (smoothstep(0, 1, fract(v)) for v in (np.asarray(x, float), np.asarray(y, float)))
    number = cell_number(x, y, seed)
    corner = [value((number + np.uint64(step)) & MASK) for step in (0, STEP_X, STEP_Y, STEP_X + STEP_Y)]
    return 2 * mix(mix(corner[0], corner[1], tx), mix(corner[2], corner[3], tx), ty) - 1


def noise(x, y, seed):
    return interpolate(x, y, seed, lambda number: scramble(number) / 4294967295)


def noise_pair(x, y, seed):
    return interpolate(x, y, seed, random_pair)


def next_octave(x, y):
    return (.8 * x - .6 * y) * 2.07 + 7.3, (.6 * x + .8 * y) * 2.07 + 7.3


def fbm(x, y, seed):
    first = noise_pair(x, y, seed)
    return (first * .5 + noise_pair(*next_octave(x, y), seed + 1) * .25) / .75


def rotate(x, y, degrees):
    c, s = np.cos(np.radians(degrees)), np.sin(np.radians(degrees))
    return x * c - y * s, x * s + y * c


def curve(xs, ys):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in zip(xs, ys))


def clip(s, name, x, y, w, h, r=10):
    s.add(f'<clipPath id="{name}"><rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{r}"/></clipPath><g clip-path="url(#{name})">')


def cards(s, names, height):
    for index, name in enumerate(names):
        s.rect(index * 300, 0, CARD_WIDTH, height)
        s.head(index * 300 + 20, 34, name)


def noise_diagram():
    s = Svg(WIDTH, 304, 'Value noise and its second octave', 'One cell number and three fixed sums give the values at four corners. The second octave uses a lattice that is rotated and 2.07 times finer. A profile shows two octaves and their weighted sum.')
    cards(s, ('One cell', 'Two lattices', 'Weighted sum'), 304)

    left, top, side, origin, seed = 70, 100, 136, (4, 2), 3
    corners = [(0, 0, '*n*'), (1, 0, '*n* + *a*'), (0, 1, '*n* + *b*'), (1, 1, '*n* + *a* + *b*')]
    s.rect(left, top, side, side, 'well', 4)
    fx, fy = .32, .40
    px, py = left + fx * side, top + fy * side
    tx, ty = float(smoothstep(0, 1, fx)), float(smoothstep(0, 1, fy))
    s.path(f'M{left} {top}H{left + side}M{left} {top + side}H{left + side}', 'accent', width=2)
    s.path(f'M{px:.1f} {top}V{top + side}', 'accent', width=2)
    for y in (top, top + side):
        s.dot(px, y, 5, 'accent')
    for dx, dy, name in corners:
        value = float(random(origin[0] + dx, origin[1] + dy, seed))
        x, y = left + dx * side, top + dy * side
        s.dot(x, y, 9 + 13 * value, 'accent')
        s.text(x, y + 5, f'{value:.1f}'.lstrip('0') if value < .95 else '1', 14, 'on', 600, 'middle')
        s.math(x, y - 28 if dy == 0 else y + 40, name, 16, 'middle')
    s.dot(px, py, 7, 'hot')
    s.math(px + 12, py - 10, '*q*', 17)

    left, top, w, h, unit = 320, 58, 240, 226, 60
    clip(s, 'lattices', left, top, w, h)
    s.rect(left, top, w, h, 'well', 0)
    for index in range(6):
        s.path(f'M{left + 6 + index * unit - unit} {top}v{h}M{left} {top + 26 + index * unit - unit}h{w}', 'accent', width=2.5)
    fine = []
    for index in range(-40, 60):
        for along in (0, 1):
            ends = []
            for reach in (-60, 60):
                u, v = (index - 7.3, reach) if along else (reach, index - 7.3)
                u, v = u / 2.07, v / 2.07
                x, y = .8 * u + .6 * v, -.6 * u + .8 * v
                ends.append((left + 6 + x * unit, top + 26 + y * unit))
            if min(abs((ends[1][0] - ends[0][0]) * (ends[0][1] - top - h / 2) - (ends[0][0] - left - w / 2) * (ends[1][1] - ends[0][1])) / math.dist(*ends), 1e9) < 170:
                fine.append(ends)
    s.path(''.join(f'M{a[0]:.1f} {a[1]:.1f}L{b[0]:.1f} {b[1]:.1f}' for a, b in fine), 'soft', width=1.5)
    s.add('</g>')

    left, right, middle, tall = 620, 838, 170, 96
    q = np.linspace(0, 6, 220)
    line = np.full_like(q, 47.6)
    first, second = noise_pair(q, line, 71)[0], noise_pair(*next_octave(q, line), 72)[0]
    total = fbm(q, line, 71)[0]
    assert np.allclose(total, (2 * first + second) / 3)
    s.path(f'M{left} {middle}H{right}', 'mid', width=1.5)
    for side in (-1, 1):
        s.path(f'M{left} {middle - side * tall}H{right}', 'pale', width=1)
        s.text(right + 6, middle - side * tall + 5, '1' if side > 0 else '−1', 14)
    xs = left + (right - left) * q / q[-1]
    s.path(curve(xs, middle - tall * first * 2 / 3), 'accent', width=2)
    s.path(curve(xs, middle - tall * second / 3), 'soft', width=2)
    s.path(curve(xs, middle - tall * total), 'hot', width=3)
    s.save('filter-math-noise.svg')
    return [round(float(random(origin[0] + dx, origin[1] + dy, seed)), 3) for dx, dy, _ in corners], (tx, ty)


def contour(field, level, limit):
    rows, columns = field.shape
    above = field > level
    links = {}

    def crossing(kind, y, x):
        a, b = field[y, x], field[y, x + 1] if kind == 'h' else field[y + 1, x]
        t = (level - a) / (b - a)
        return (x + t, y) if kind == 'h' else (x, y + t)

    for y in range(rows - 1):
        for x in range(columns - 1):
            block = field[y:y + 2, x:x + 2]
            if not np.isfinite(block).all() or np.ptp(block) > limit:
                continue
            edges = [edge for edge, differs in ((('h', y, x), above[y, x] != above[y, x + 1]), (('v', y, x + 1), above[y, x + 1] != above[y + 1, x + 1]),
                                                (('h', y + 1, x), above[y + 1, x] != above[y + 1, x + 1]), (('v', y, x), above[y, x] != above[y + 1, x])) if differs]
            for a, b in zip(edges[::2], edges[1::2]):
                links.setdefault(a, []).append(b)
                links.setdefault(b, []).append(a)
    lines, seen = [], set()
    for start in sorted(links, key=lambda edge: len(links[edge])):
        if start in seen:
            continue
        chain, current = [], start
        while current is not None:
            seen.add(current)
            chain.append(crossing(*current))
            current = next((edge for edge in links[current] if edge not in seen), None)
        if len(chain) > 2 and start in links.get(start, []) or len(chain) > 3 and math.dist(chain[0], chain[-1]) < 1.5:
            chain.append(chain[0])
        lines.append(chain)
    return lines


def simplify(points, tolerance):
    if len(points) < 3:
        return points
    (ax, ay), (bx, by) = points[0], points[-1]
    length = math.hypot(bx - ax, by - ay)
    gaps = [abs((bx - ax) * (ay - y) - (ax - x) * (by - ay)) / length if length else math.hypot(x - ax, y - ay) for x, y in points[1:-1]]
    worst = max(range(len(gaps)), key=gaps.__getitem__)
    if gaps[worst] <= tolerance:
        return [points[0], points[-1]]
    return simplify(points[:worst + 2], tolerance)[:-1] + simplify(points[worst + 1:], tolerance)


W, H = 165., 105.


def glass(x, y, distance=14, scale=60, rough=.35):
    q = x / scale, y / scale
    fine = q[0] * 4, q[1] * 4
    return tuple(p + distance * mix(noise(*q, a), noise(*fine, b), rough) for p, a, b in ((x, 3, 7), (y, 17, 29)))


def heat_haze(x, y, distance=22, scale=36, detail=.5, time=0):
    q = x / scale, y / scale - time
    wave = noise_pair(*q, 13)
    amount = distance * smoothstep(0, 1, y / H)
    return x + amount * mix(wave[0], noise(q[0] * 3.7, q[1] * 3.7, 47), detail / 2), y + amount * .35 * wave[1]


def domain_warp(x, y, distance=24, scale=60):
    q = x / scale, y / scale
    bend = fbm(*q, 3)
    warp = fbm(q[0] + 1.4 * bend[0], q[1] + 1.4 * bend[1], 71)
    return x + distance * warp[0], y + distance * warp[1]


def rainy_glass(x, y, distance=20, scale=42, amount=.95, time=.4):
    gx, gy = x / scale, y / scale / 1.5
    chance = random(gx, gy, 17)
    phase = fract(time * .35 + chance)
    dx, dy = fract(gx) - .25 - .5 * random(gx, gy, 31), fract(gy) - phase
    on = chance < amount
    drop = (1 - smoothstep(.12, .27, np.hypot(dx, dy * 1.3))) * np.sin(np.pi * phase) * on
    trail = (1 - smoothstep(.015, .07, np.abs(dx))) * smoothstep(0, .4, -dy) * .35 * on
    bend = distance * np.maximum(drop, trail)
    return x + np.sin(dx * 2 * np.pi) * bend, y + np.sin(dy * 2 * np.pi) * bend


def ripple(x, y, distance=6, wavelength=36, time=.25):
    dx, dy = x - W / 2, y - H / 2
    radius = np.hypot(dx, dy)
    wave = distance * np.sin(2 * np.pi * (radius / wavelength - time)) / np.maximum(radius, 1)
    return x + dx * wave, y + dy * wave


def swirl(x, y, turn=120, radius=1.):
    dx, dy = x - W / 2, y - H / 2
    fade = np.maximum(0, 1 - np.hypot(dx, dy) / (min(W, H) / 2 * radius))
    sx, sy = rotate(dx, dy, turn * fade * fade)
    return W / 2 + sx, H / 2 + sy


def kaleidoscope(x, y, segments=6, angle=0):
    dx, dy = x - W / 2, y - H / 2
    sector = 360 / segments
    turn = angle + sector * np.floor((np.degrees(np.arctan2(dy, dx)) - angle) / sector + .5)
    u, v = rotate(dx, dy, -turn)
    sx, sy = rotate(u, np.abs(v), angle)
    return W / 2 + sx, H / 2 + sy


def crt(x, y, curvature=.2):
    u, v = 2 * x / W - 1, 2 * y / H - 1
    grow = 1 + (u * u + v * v) * curvature
    sx, sy = (u * grow + 1) * W / 2, (v * grow + 1) * H / 2
    outside = (sx < 0) | (sy < 0) | (sx > W) | (sy > H)
    return np.where(outside, np.nan, sx), np.where(outside, np.nan, sy)


def displacement_diagram():
    s = Svg(WIDTH, 360, 'Displaced grids', 'A square grid after Glass, Heat Haze, Domain Warp, Rainy Glass, Ripple, Swirl, Kaleidoscope and CRT.')
    filters = (('Glass', glass), ('Heat Haze', heat_haze), ('Domain Warp', domain_warp), ('Rainy Glass', rainy_glass),
               ('Ripple', ripple), ('Swirl', swirl), ('Kaleidoscope', kaleidoscope), ('CRT', crt))
    fine, spacing = 1.25, 15
    ys, xs = np.mgrid[0:H + fine / 2:fine, 0:W + fine / 2:fine]
    for index, (name, warp) in enumerate(filters):
        left, top = index % 4 * 225, index // 4 * 190
        s.rect(left, top, 205, 170)
        s.head(left + 20, top + 32, name)
        left, top = left + 20, top + 50
        s.path(''.join(f'M{left + x} {top}v{H:g}' for x in range(0, int(W) + 1, spacing)) + ''.join(f'M{left} {top + y}h{W:g}' for y in range(0, int(H) + 1, spacing)), 'pale', width=1.5)
        warped = warp(xs, ys)
        parts = []
        for field in warped:
            low, high = np.nanmin(field), np.nanmax(field)
            for level in range(math.ceil(low / spacing) * spacing, math.floor(high / spacing) * spacing + 1, spacing):
                for line in contour(field - 1e-6, level, 9):
                    points = simplify(line, .12)
                    if sum(math.dist(a, b) for a, b in zip(points, points[1:])) > 1.5:
                        parts.append('M' + 'L'.join(f'{left + x * fine:.1f} {top + y * fine:.1f}' for x, y in points))
        s.path(''.join(parts), 'hot', width=1.5)
    s.save('filter-math-displacement.svg')


def gaussian(image, sigma):
    radius = math.ceil(3 * sigma)
    weights = np.exp(-.5 * (np.arange(-radius, radius + 1) / sigma) ** 2)
    padded = np.pad(image, ((0, 0), (radius, radius)), 'edge')
    return np.stack([np.convolve(row, weights / weights.sum(), 'valid') for row in padded])


def encode(v):
    return np.where(v <= .0031308, 12.92 * v, 1.055 * np.maximum(v, 0) ** (1 / 2.4) - .055)


def decode(v):
    return np.where(v <= .04045, v / 12.92, ((v + .055) / 1.055) ** 2.4)


def smooth_edges(image, amount, ranged=True):
    spread = .01 + .35 * amount
    padded = np.pad(image, 2, 'edge')
    total, weights = np.zeros_like(image), np.zeros_like(image)
    for y in range(-2, 3):
        for x in range(-2, 3):
            value = padded[2 + y:2 + y + image.shape[0], 2 + x:2 + x + image.shape[1]]
            weight = np.exp2(-3 * (value - image) ** 2 / spread ** 2 * ranged) / (1 + x * x + y * y)
            total += value * weight
            weights += weight
    return total / weights


def edges_diagram():
    s = Svg(WIDTH, 284, 'Comparing a pixel with its surroundings', 'Three profiles across an edge. Unsharp Mask overshoots at the edge and leaves faint texture alone. Edge-Preserving Smooth flattens the noise and keeps the step. Pencil draws a line on the dark side only.')
    cards(s, ('Unsharp Mask', 'Edge-Preserving Smooth', 'Pencil'), 284)
    size = 48
    x = np.arange(size)
    left, wide, bottom, tall = 20, 240, 262, 208

    def place(card, values):
        return (np.asarray(values) - .48) * 1.35 + .5 if card < 2 else np.asarray(values)

    def draw(card, values, tone, width):
        s.path(curve(card * 300 + left + (x + .5) / size * wide, bottom - tall * place(card, values)), tone, width=width)

    step = np.where(x < 24, .28, .68) + .025 * np.sin(x * 1.1) * np.sin(x * .37 + 1)
    blurred = gaussian(step[None], 3)[0]
    detail = step - blurred
    sharp = step + detail * smoothstep(.1, .12, math.sqrt(3) * np.abs(detail))
    untouched = float(np.mean(np.isclose(sharp, step, atol=1e-6)))
    draw(0, step, 'mid', 2.5)
    draw(0, blurred, 'accent', 2.5)
    draw(0, sharp, 'hot', 3)

    s.math(left + 29 / size * wide, bottom - tall * float(place(0, sharp.max())) + 4, '*C*′', 16)
    s.math(left + 21 / size * wide, bottom - tall * float(place(0, blurred[21])) - 8, '*B*', 16, 'end')
    s.math(left + 40 / size * wide, bottom - tall * float(place(0, .70)) - 14, '*C*', 16)

    noisy = np.where(np.arange(size)[None] < 24, .3, .68) + (random(*np.meshgrid(np.arange(size), np.arange(9)), 5) - .5) * .17
    kept, averaged = smooth_edges(noisy, .4)[4], smooth_edges(noisy, .4, False)[4]
    draw(1, noisy[4], 'mid', 2.5)
    draw(1, averaged, 'accent', 2.5)
    draw(1, kept, 'hot', 3)

    tone = np.where(x < 24, .72, .34) + np.where((x >= 9) & (x < 12), -.2, 0)
    around = encode(gaussian(decode(tone)[None], 2)[0])
    ink = 1 - np.clip((tone + .01) / (around + .01), 0, 1) ** (1 + .12 * 40)
    draw(2, tone, 'mid', 2.5)
    draw(2, around, 'accent', 2.5)
    draw(2, 1 - ink, 'hot', 3)
    s.math(600 + left + 31 / size * wide, bottom - tall * .55, '1 − *i*', 16)
    s.save('filter-math-edges.svg')
    return untouched, float(sharp.max() - step.max()), float(noisy[4][:20].std()), float(kept[:20].std()), ink.max()


def disc_in_cell(radius):
    if radius <= .5:
        return math.pi * radius * radius
    reach = math.sqrt(max(radius * radius - .25, 0))
    return math.pi * radius ** 2 - 4 * (radius ** 2 * math.acos(min(.5 / radius, 1)) - .5 * reach)


def density(luminance, contrast):
    return np.clip((.5 - luminance) * (1 + contrast) + .5, 0, 1)


def dots_diagram():
    s = Svg(WIDTH, 304, 'Dots and lines from tone', 'Halftone dots grow with darkness and merge. A chart shows that their ink exceeds the tone, while Screentone follows it. Crosshatch adds a line direction at each of four darkness levels.')
    cards(s, ('Halftone', 'Ink', 'Crosshatch'), 304)
    top, w, h = 58, 240, 226

    def luminance(x):
        return 1 - x / w

    left, size, angle = 20, 18, 15
    clip(s, 'halftone', left, top, w, h)
    s.rect(left, top, w, h, 'paper', 0)
    for row in range(-20, 20):
        for column in range(-20, 20):
            x, y = rotate((column + .5) * size, (row + .5) * size, -angle)
            if -size < x < w + size and -size < y < h + size:
                d = float(density(luminance(x), .3))
                if d > 1e-4:
                    s.dot(left + x, top + y, size * math.sqrt(d / 2), 'graphite')
    s.add('</g>')

    left, bottom, unit = 344, 262, 196
    s.path(f'M{left} {bottom - unit}V{bottom}H{left + unit}', 'mid', width=1.5)
    d = np.linspace(0, 1, 121)
    s.path(curve(left + unit * d, bottom - unit * d), 'accent', width=2.5)
    s.path(curve(left + unit * d, bottom - unit * np.array([disc_in_cell(math.sqrt(v / 2)) for v in d])), 'hot', width=3)
    s.text(left + .22 * unit, bottom - unit * .72, 'Halftone', 14, 'ink', 600, 'middle')
    s.text(left + unit, bottom - unit * .42, 'Screentone', 14, 'ink', 600, 'end')
    s.math(left + unit, bottom + 20, '1 − *Y*', 15, 'end')

    left, spacing = 620, 12
    clip(s, 'crosshatch', left, top, w, h)
    s.rect(left, top, w, h, 'paper', 0)
    graphite = THEMES['light']['graphite']
    assert graphite == THEMES['dark']['graphite']
    for family in range(4):
        stops = ''.join(f'<stop offset="{part:.3f}" stop-color="{graphite}" stop-opacity="{1 - float(smoothstep(.7 - .18 * family, .9 - .18 * family, 1 - part)):.3f}"/>' for part in np.linspace(0, 1, 41))
        s.defs.append(f'<linearGradient id="family{family}" gradientUnits="userSpaceOnUse" x1="{left}" y1="0" x2="{left + w}" y2="0">{stops}</linearGradient>')
        ux, uy = rotate(1, 0, 22 + 45 * family)
        parts = []
        for index in range(-40, 60):
            distance = (index + .5) * spacing
            x, y = distance * ux, distance * uy
            parts.append(f'M{left + x - 400 * uy:.1f} {top + y + 400 * ux:.1f}L{left + x + 400 * uy:.1f} {top + y - 400 * ux:.1f}')
        s.add(f'<path d="{"".join(parts)}" fill="none" stroke="url(#family{family})" stroke-width="2"/>')
    s.add('</g>')
    s.save('filter-math-dots.svg')
    return disc_in_cell(.5), disc_in_cell(math.sqrt(.25 / 2)), disc_in_cell(math.sqrt(.5))


def tone_diagram():
    s = Svg(WIDTH, 304, 'Saturation, white balance and gray conversion', 'Vibrance raises low saturation most and skin hues less. White Balance adds two perpendicular moves in stops to reach gray. Black and White interpolates six weights around the hue circle.')
    cards(s, ('Vibrance', 'White Balance', 'Black &amp; White'), 304)

    left, bottom, unit = 44, 262, 196
    s.path(f'M{left} {bottom - unit}V{bottom}H{left + unit}', 'mid', width=1.5)
    level = np.linspace(0, 1, 81)
    for amount, tone, width in ((0, 'pale', 2), (.35, 'accent', 2.5), (1, 'hot', 3), (-1, 'hot', 3)):
        s.path(curve(left + unit * level, bottom - unit * np.clip(level * (1 + amount * (1 - level)), 0, 1)), tone, width=width)
    s.math(left + 44, bottom - 118, '+1', 15, 'middle')
    s.math(left + .78 * unit, bottom - .38 * unit, '−1', 15, 'middle')
    s.math(left + unit, bottom + 20, '*S*', 15, 'end')
    s.math(left - 10, bottom - unit + 12, '*S*′', 15, 'end')

    cx, cy, reach = 440, 192, 76
    across, down = np.array([1, 0, -1]) / math.sqrt(2), np.array([1, -2, 1]) / math.sqrt(6)

    def place(stops):
        stops = np.asarray(stops, float)
        return cx + reach * float(stops @ across), cy + reach * float(stops @ down)

    for axis, name in enumerate('RGB'):
        direction = np.eye(3)[axis] * 1.75
        x, y = place(direction)
        s.path(f'M{cx} {cy}L{x:.1f} {y:.1f}', 'mid', width=2)
        x, y = place(np.eye(3)[axis] * 2.05)
        s.label(x, y + 5, name, 'middle')
    sample = np.array([-.95, .75, .55])
    sample -= sample.mean()
    temperature, tint = (sample[2] - sample[0]) / 1.6, (2 * sample[1] - sample[0] - sample[2]) / 1.5
    warm, magenta = temperature * np.array([.8, 0, -.8]), tint * np.array([.25, -.5, .25])
    assert np.allclose(sample + warm + magenta, 0)
    (ax, ay), (bx, by) = place(sample), place(sample + warm)
    s.arrow(f'M{ax:.1f} {ay:.1f}H{bx - 3:.1f}', 'hot')
    s.arrow(f'M{bx:.1f} {by:.1f}V{cy - 12}', 'accent')
    s.dot(ax, ay, 7, 'hot')
    s.dot(cx, cy, 7, 'graphite')
    s.add(f'<circle cx="{cx}" cy="{cy}" r="7" {paint("none", "mid")} stroke-width="2"/>')
    s.math((ax + bx) / 2, ay - 12, '*t*', 17, 'middle')
    s.math(bx + 12, (by + cy) / 2, '*q*', 17)

    left, right, bottom, tall = 632, 848, 246, 216
    weights = [40, 60, 40, 60, 20, 80, 40]
    names = ('R', 'Y', 'G', 'C', 'B', 'M', 'R')
    pitch = (right - left) / 6
    s.path(f'M{left} {bottom}H{right}', 'mid', width=1.5)
    for index, (weight, name) in enumerate(zip(weights, names)):
        x = left + index * pitch
        s.path(f'M{x:.1f} {bottom}V{bottom - tall * weight / 100:.1f}', 'pale', width=2)
        s.text(x, bottom + 22, name, 14, 'ink', 600, 'middle')
    s.path(curve([left + index * pitch for index in range(7)], [bottom - tall * weight / 100 for weight in weights]), 'accent', width=3)
    for index, weight in enumerate(weights):
        s.dot(left + index * pitch, bottom - tall * weight / 100, 6, 'accent')
    x = left + pitch * 4.65
    y = bottom - tall * mix(20, 80, .65) / 100
    s.dot(x, y, 6, 'hot')
    s.math(x - 12, y - 4, '*w*', 17, 'end')
    s.save('filter-math-tone.svg')
    return temperature, tint


print(noise_diagram())
displacement_diagram()
print(edges_diagram())
print(dots_diagram())
print(tone_diagram())
