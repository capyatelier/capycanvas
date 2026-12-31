import math

import numpy as np

from kit import Svg

WIDTH = 880
N = 256
ROWS, COLUMNS = np.mgrid[:N, :N] + .5


def pull(values, weights):
    half = values.shape[0] // 2
    taps = (1, 3, 3, 1)
    padded, held = np.pad(values, 1), np.pad(np.maximum(weights, 0), 1)
    index = 2 * np.arange(half)
    total, weight = np.zeros((half, half)), np.zeros((half, half))
    for j in range(4):
        for i in range(4):
            window = np.ix_(index + j, index + i)
            share = held[window] * taps[i] * taps[j] / 64
            total += share * padded[window]
            weight += share
    return np.where(weight > 0, total / np.where(weight > 0, weight, 1), 0), np.minimum(1, 4 * weight)


def expand(coarse, side):
    count = coarse.shape[0]
    at = (np.arange(side) + .5) / 2 - .5
    base = np.floor(at).astype(int)
    part = at - base
    total, weight = np.zeros((side, side)), np.zeros((side, side))
    for dy in range(2):
        for dx in range(2):
            y, x = base + dy, base + dx
            share = np.outer((part if dy else 1 - part) * ((y >= 0) & (y < count)), (part if dx else 1 - part) * ((x >= 0) & (x < count)))
            total += share * coarse[np.ix_(y.clip(0, count - 1), x.clip(0, count - 1))]
            weight += share
    return total / weight


def pull_push(difference, weights):
    levels = [(np.where(weights > 0, difference, 0), weights)]
    while levels[-1][0].shape[0] > 1:
        levels.append(pull(*levels[-1]))
    membrane = levels[-1][0]
    for values, held in levels[-2::-1]:
        held = np.maximum(held, 0)
        membrane = held * values + (1 - held) * expand(membrane, values.shape[0])
    return membrane


def half_sweep(membrane, difference, weights, chosen, relaxation=1):
    known = weights >= 0
    padded, counted = np.pad(membrane * known, 1), np.pad(known.astype(float), 1)
    around = lambda a: a[:-2, 1:-1] + a[2:, 1:-1] + a[1:-1, :-2] + a[1:-1, 2:]
    count = around(counted)
    average = np.where(count > 0, around(padded) / np.maximum(count, 1), membrane)
    target = weights * difference + (1 - weights) * average
    return np.where(chosen & known & (weights < 1), membrane + relaxation * (target - membrane), membrane)


def block_rounds(membrane, difference, weights, rounds=4):
    y, x = np.mgrid[:N, :N]
    for _ in range(rounds):
        for color in range(2):
            mine = (x // 16 + y // 16) % 2 == color
            work = membrane
            for half in range(16):
                work = half_sweep(work, difference, weights, mine & ((x + y) % 2 == half % 2))
            membrane = work
    return membrane


def exact(membrane, difference, weights):
    y, x = np.mgrid[:N, :N]
    for relaxation, sweeps in ((1.97, 1500), (1, 60)):
        for _ in range(sweeps):
            for color in range(2):
                membrane = half_sweep(membrane, difference, weights, (x + y) % 2 == color, relaxation)
    return membrane


def capsule(ax, bx, y, radius, hardness):
    along = np.clip((COLUMNS - ax) / (bx - ax), 0, 1)
    distance = np.hypot(COLUMNS - ax - along * (bx - ax), ROWS - y) / radius
    return np.clip((1 - distance) / (1 - hardness), 0, 1)


def grain(seed, width):
    kernel = np.exp(-.5 * (np.arange(-4 * width, 4 * width + 1) / width) ** 2)
    noise = np.random.default_rng(seed).standard_normal((N, N))
    for axis in range(2):
        noise = np.apply_along_axis(lambda line: np.convolve(np.r_[line, line, line], kernel, 'same')[N:2 * N], axis, noise)
    return noise / noise.std()


class Heal:
    def __init__(self):
        self.coverage = capsule(120, 136, 128, 62, .5)
        shade = .64 - .2 / (1 + np.exp(-(COLUMNS - 128) / 26)) + .03 * np.sin(ROWS / 40)
        spot = np.exp(-(((COLUMNS - 126) / 13) ** 2 + ((ROWS - 128) / 13) ** 2) ** 2)
        self.found = shade + .008 * grain(4, 1) - .34 * spot
        self.copied = .24 + .018 * grain(9, 2)
        self.difference = self.found - self.copied
        ys, xs = np.where(self.coverage > 0)
        margin = min(64, max(8, max(np.ptp(xs) + 1, np.ptp(ys) + 1) // 4))
        self.window = (xs.min() - margin, xs.max() + 1 + margin)
        inside = (COLUMNS > xs.min() - margin) & (COLUMNS < xs.max() + 1 + margin) & (ROWS > ys.min() - margin) & (ROWS < ys.max() + 1 + margin)
        self.weights = np.where(inside, 1 - self.coverage, -1)
        self.start = pull_push(self.difference, self.weights)
        self.membrane = block_rounds(self.start, self.difference, self.weights)
        self.healed = self.found * (1 - self.coverage) + (self.copied + self.membrane) * self.coverage


def line(xs, ys):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in zip(xs, ys))


def membrane(heal):
    s = Svg(WIDTH, 262, 'The healing membrane', 'A slice across a stroke. The copied pixels are darker than the surroundings. The difference is known outside the stroke and a membrane spans the gap. Adding the membrane to the copy matches the surroundings at both edges.')
    row, (first, last) = 128, heal.window
    pick = np.arange(first, last)
    span = 240
    fields = {name: getattr(heal, name)[row, pick] for name in ('found', 'copied', 'difference', 'membrane', 'healed', 'coverage')}
    low, high, top, height = .12, .72, 56, 138
    level = lambda v: top + height * (high - v) / (high - low)
    for card, title in enumerate(('Copy', 'Membrane', 'Healed')):
        left = card * 300
        s.rect(left, 0, 280, 262)
        s.head(left + 20, 34, title)
        xs = left + 20 + (pick - first) * span / (last - 1 - first)
        c, base = fields['coverage'], 240
        covered = np.where(c > 0)[0]
        a, b = covered[0], covered[-1] + 1
        s.path(line(xs[a - 1:b + 1], base - 26 * c[a - 1:b + 1]) + 'Z', 'none', 'warm', 0)
        s.math((xs[a] + xs[b]) / 2, base - 8, '*c*', 15, 'middle')
        if card == 0:
            s.path(line(xs, level(fields['found'])), 'mid', width=2.5)
            s.path(line(xs[a:b], level(fields['copied'][a:b])), 'hot', width=2.5)
            s.math(xs[0] + 4, level(fields['found'][0]) + 28, '*B*', 16)
            s.math(xs[a] - 8, level(fields['copied'][a]) + 6, '*S*', 16, 'end')
        elif card == 1:
            shift = .1
            s.path(line(xs[:a + 1], level(fields['difference'][:a + 1] + shift)), 'mid', width=2.5)
            s.path(line(xs[b - 1:], level(fields['difference'][b - 1:] + shift)), 'mid', width=2.5)
            s.path(line(xs[a:b], level(fields['membrane'][a:b] + shift)), 'accent', width=2.5)
            s.math(xs[0] + 4, level(fields['difference'][0] + shift) + 34, '*B* − *S*', 16)
            s.math((xs[a] + xs[b]) / 2 + 14, level(fields['membrane'][(a + b) // 2] + shift) - 12, '*h*', 16)
        else:
            s.path(line(xs[:a + 1], level(fields['healed'][:a + 1])), 'mid', width=2.5)
            s.path(line(xs[b - 1:], level(fields['healed'][b - 1:])), 'mid', width=2.5)
            s.path(line(xs[a:b], level(fields['healed'][a:b])), 'hot', width=2.5)
            s.math((xs[a] + xs[b]) / 2, level(.5) + 38, '*S* + *h*', 16, 'middle')
    s.save('healing-membrane.svg')


def solver(heal):
    s = Svg(WIDTH, 282, 'Solving the membrane', 'Left, pages under a stroke become smaller tiles of cells and then merge into one cell. Middle, blocks of 16 by 16 cells in two colors, one with its border of neighbors. Right, 32 sweeps from zero leave a hole that the pyramid start fills.')
    s.rect(0, 0, 286, 282)
    s.head(20, 34, 'Pull-push')
    pages = [(0, 0), (1, 0), (1, 1), (2, 1), (2, 2), (3, 2)]
    grid = lambda x0, y0, pitch, held, columns, rows, tone: [s.rect(x0 + x * pitch + 1, y0 + y * pitch + 1, pitch - 2, pitch - 2, tone if (x, y) in held else 'well', 5) for y in range(rows) for x in range(columns)]
    half = sorted({(x // 2, y // 2) for x, y in pages})
    grid(20, 56, 28, pages, 4, 3, 'accent')
    s.text(142, 88, '256² cells\nin each page', 14)
    s.arrow('M66 146V164', 'ink')
    s.arrow('M86 164V146', 'accent')
    grid(48, 170, 14, pages, 4, 3, 'accent')
    s.text(142, 188, '1 cell\nin each page', 14)
    s.arrow('M66 218V230', 'ink')
    s.arrow('M86 230V218', 'accent')
    grid(62, 236, 14, half, 2, 2, 'accent')
    s.text(142, 255, 'pages merge', 14)

    s.rect(306, 0, 258, 282)
    s.head(326, 34, 'Blocks', '16² cells')
    side, left, top, gap = 66, 326, 56, 4
    for y in range(3):
        for x in range(3):
            s.rect(left + x * (side + gap), top + y * (side + gap), side, side, 'accent' if (x + y) % 2 == 0 else 'select', 8)
    cell = side / 16
    cx, cy = left + side + gap, top + side + gap
    for edge in ((cx, cy - gap - cell * 1.6, side, cell * 1.6), (cx, cy + side + gap, side, cell * 1.6), (cx - gap - cell * 1.6, cy, cell * 1.6, side), (cx + side + gap, cy, cell * 1.6, side)):
        s.rect(*edge, 'hot', 3)

    s.rect(584, 0, 296, 282)
    s.head(604, 34, 'After 32 sweeps')
    row, (first, last) = 128, heal.window
    pick = np.arange(first, last)
    zero = block_rounds(np.where(heal.weights >= 1, heal.difference, 0), heal.difference, heal.weights)
    truth = exact(heal.membrane, heal.difference, heal.weights)
    free = (heal.weights >= 0) & (heal.weights < 1)
    reach = np.ptp(truth[free])
    residual = lambda h: np.abs(sum(half_sweep(h, heal.difference, heal.weights, (np.add(*np.mgrid[:N, :N]) % 2) == color) - h for color in range(2)))[free]
    error = lambda h: np.abs(h - truth)[free].max() / reach
    rms = lambda h: math.sqrt((residual(h) ** 2).mean())
    assert round(error(heal.start), 2) == .06 and round(error(heal.membrane), 2) == .05 and error(zero) > 1
    assert 19 < rms(heal.start) / rms(heal.membrane) < 21
    x0, y0, w, h = 612, 226, 240, 160
    xs = x0 + (pick - first) * w / (last - 1 - first)
    level = lambda v: y0 - h * v / .44
    s.path(f'M{x0} {y0}H{x0 + w}', 'mid', width=1.5)
    s.path(line(xs, level(zero[row, pick])), 'hot', width=2.5)
    s.path(line(xs, level(truth[row, pick])), 'mid', width=6, opacity=.55)
    s.path(line(xs, level(heal.membrane[row, pick])), 'accent', width=2.5)
    s.text(x0 + w / 2, 214, 'from zero', 14, 'soft', 400, 'middle')
    s.text(x0 + w / 2 + 6, 104, 'exact', 14, 'soft', 400, 'start')
    s.text(x0 + w / 2 - 4, 168, 'pull-push', 14, 'soft', 400, 'middle')
    s.math(x0 + w / 2, 256, '*h*  across the stroke', 15, 'middle')
    s.save('healing-solver.svg')


DIRECTIONS = ((1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1))
FIELD = (372, 264)


def pattern(x, y):
    edge = 170 + 9 * np.sin(y / 26)
    phase = (x * .94 + y * .34) % 34
    stripe = np.clip(np.minimum(phase, 34 - phase) - 11, 0, 1)
    return np.where(x > edge, .32, .82) - .16 * stripe


def candidate_costs(bounds, extent, margin):
    x0, y0, x1, y1 = bounds
    width, height = x1 - x0, y1 - y0
    window = (max(0, x0 - margin), max(0, y0 - margin), min(extent[0], x1 + margin), min(extent[1], y1 + margin))
    area = (window[2] - window[0]) * (window[3] - window[1])
    ys, xs = np.mgrid[window[1]:window[3], window[0]:window[2]] + .5
    radius = height / 2
    along = np.clip(xs, x0 + radius, x1 - radius)
    coverage = np.clip((1 - np.hypot(xs - along, ys - (y0 + y1) / 2) / radius) / .4, 0, 1)
    weights = 1 - coverage
    overlap = lambda a, b: max(0, min(a[2], b[2]) - max(a[0], b[0])) * max(0, min(a[3], b[3]) - max(a[1], b[1]))
    found = []
    for distance in (1.25, 2):
        for dx, dy in DIRECTIONS:
            offset = round(dx * distance * width), round(dy * distance * height)
            moved = (window[0] + offset[0], window[1] + offset[1], window[2] + offset[0], window[3] + offset[1])
            u, v = xs + offset[0], ys + offset[1]
            held = (u >= 0) & (v >= 0) & (u < extent[0]) & (v < extent[1])
            alpha = held.astype(float)
            squares = 3 * (pattern(xs, ys) - alpha * pattern(u, v)) ** 2 + (1 - alpha) ** 2
            difference = (weights * squares).sum() / weights.sum()
            penalty = 4 * (area - overlap(moved, (0, 0, *extent)) + overlap(moved, bounds)) / area
            found.append((offset, moved, difference, penalty))
    return window, found


def candidates():
    bounds = (148, 90, 208, 134)
    margin = min(64, max(8, max(bounds[2] - bounds[0], bounds[3] - bounds[1]) // 4))
    window, found = candidate_costs(bounds, FIELD, margin)
    costs = [difference + penalty for _, _, difference, penalty in found]
    best, laid = math.inf, []
    for index, cost in enumerate(costs):
        if cost < best:
            best = cost
            laid.append(index)
    winner = laid[-1]
    assert [index + 1 for index in laid] == [1, 3, 11]
    s = Svg(WIDTH, 304, 'Choosing a source', 'Sixteen windows circle a stroke at two distances. Bars give the cost of each in order, and the cheapest so far is laid down.')
    s.rect(0, 0, 412, 304)
    left, top = 20, 20
    s.rect(left, top, FIELD[0], FIELD[1], 'well', 10)
    s.defs.append(f'<clipPath id="field"><rect x="{left}" y="{top}" width="{FIELD[0]}" height="{FIELD[1]}" rx="10"/></clipPath>')
    s.add('<g clip-path="url(#field)">')
    s.rect(left, top, FIELD[0], FIELD[1], 'pale', 0)
    ys = np.arange(0, FIELD[1] + 1, 4)
    edge = 170 + 9 * np.sin(ys / 26)
    s.path(line(left + edge, top + ys) + f'L{left + FIELD[0]} {top + FIELD[1]}V{top}Z', 'none', 'mid', 0)
    for k in range(-1, 16):
        middle = (k + .5) * 34
        s.path(f'M{left + (middle + 3.4) / .94:.1f} {top - 10}L{left + (middle - .34 * 280) / .94:.1f} {top + 280}', 'graphite', width=12, opacity=.13)
    s.add('</g>')
    cx, cy = left + (bounds[0] + bounds[2]) / 2, top + (bounds[1] + bounds[3]) / 2
    radius = (bounds[3] - bounds[1]) / 2
    s.rect(left + bounds[0], top + bounds[1], bounds[2] - bounds[0], bounds[3] - bounds[1], 'hot', radius)
    offset, moved = found[winner][:2]
    s.rect(left + moved[0], top + moved[1], moved[2] - moved[0], moved[3] - moved[1], 'none', 8, 'accent', 3)
    for index, ((dx, dy), *_rest) in enumerate(found):
        x, y = cx + dx, cy + dy
        if not (left < x < left + FIELD[0] and top < y < top + FIELD[1]):
            continue
        s.dot(x, y, 11, 'accent' if index == winner else 'card')
        s.text(x, y + 5, str(index + 1), 14, 'on' if index == winner else 'ink', 700, 'middle')

    s.rect(432, 0, 448, 304)
    s.head(452, 34, 'Cost', 'difference + penalty')
    x0, y0, pitch, scale = 454, 256, 25.5, 190 / max(costs)
    for index, (_, _, difference, penalty) in enumerate(found):
        x = x0 + index * pitch
        tall, extra = difference * scale, penalty * scale
        s.rect(x, y0 - tall, 19, tall, 'accent' if index == winner else 'select' if index in laid else 'pale', 5)
        if penalty:
            s.rect(x, y0 - tall - extra - 2, 19, extra, 'mid', 5)
        s.text(x + 9.5, y0 + 20, str(index + 1), 14, 'ink' if index in laid else 'soft', 700 if index in laid else 400, 'middle')
    s.save('healing-candidates.svg')


def source():
    s = Svg(WIDTH, 260, 'Where the copy comes from', 'A stroke copies pixels five cells to its left. Reading the live layer repeats the first cells along the stroke. Reading the layer as the stroke found it copies each pixel once. Each output page reads up to four pages of the layer copy and four of the layers below.')
    columns, rows, offset, start, end = 16, 3, 5, 5, 16
    tones = {(0, 0): 'accent', (1, 1): 'accent', (2, 2): 'accent', (3, 1): 'accent', (4, 0): 'accent', (2, 0): 'mid', (1, 2): 'mid', (4, 2): 'mid'}
    base = {(x, y): tones.get((x, y), 'well') for y in range(rows) for x in range(columns)}
    live, kept = dict(base), dict(base)
    for x in range(start, end):
        for y in range(rows):
            live[x, y] = live[x - offset, y]
            kept[x, y] = base[x - offset, y]
    s.rect(0, 0, 500, 260)
    left, pitch = 20, 28.75
    for title, held, top in (('Live layer', live, 20), ('Layer at stroke start', kept, 142)):
        s.head(left, top + 14, title)
        y0 = top + 28
        for (x, y), tone in held.items():
            s.rect(left + x * pitch + 1, y0 + y * 23 + 1, pitch - 2, 21, tone, 5)
        s.rect(left + start * pitch - 2, y0 - 2, (end - start) * pitch + 4, 3 * 23 + 4, 'none', 8, 'hot', 2.5)
    s.rect(520, 0, 360, 260)
    s.head(540, 34, 'One page')
    pitch, middle = 40, 138
    for x0, name in ((540, 'Stroke start'), (666, 'Layers below')):
        for y in range(2):
            for x in range(2):
                s.rect(x0 + x * pitch + 1, middle + (y - 1) * pitch + 1, pitch - 2, pitch - 2, 'well', 8)
        s.rect(x0 + 24, middle - 27, pitch - 2, pitch - 2, 'accent', 8)
        s.text(x0 + pitch, middle + 66, name, 14, 'ink', 400, 'middle')
    s.text(643, middle + 5, 'over', 14, 'soft', 400, 'middle')
    s.arrow(f'M756 {middle}H790', 'hot')
    s.rect(801, middle - 19, pitch - 2, pitch - 2, 'hot', 8)
    s.text(820, middle + 66, 'Output', 14, 'ink', 400, 'middle')
    s.save('healing-source.svg')


if __name__ == '__main__':
    heal = Heal()
    membrane(heal)
    solver(heal)
    candidates()
    source()
