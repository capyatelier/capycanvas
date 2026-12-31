import math

import numpy as np

from kit import Svg, paint

TWIRL, PINCH = .75, .35
MASK = 0xffffffff


def polyline(points):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in points)


def edge_width(hardness, radius):
    return max(1 - min(hardness, .75), 1 / max(radius, 1))


def influence(at, center, radius, hardness, strength):
    distance = np.hypot(at[..., 0] - center[0], at[..., 1] - center[1]) / radius
    return np.clip(strength * np.clip((1 - distance) / edge_width(hardness, radius), 0, 1), 0, 1)


def warp(mode, at, dab):
    center, motion, radius, hardness, strength = dab
    offset = at - np.array(center)
    s = influence(at, center, radius, hardness, strength)
    if mode == 'push':
        steps = max(1, math.ceil(2 * strength * math.hypot(*motion) / radius / edge_width(hardness, radius)))
        for _ in range(steps):
            at = at - influence(at, center, radius, hardness, strength)[..., None] * np.array(motion) / steps
        return at
    if mode == 'twirl':
        angle = TWIRL * s
        cos, sin = np.cos(angle), np.sin(angle)
        return np.array(center) + np.stack([cos * offset[..., 0] - sin * offset[..., 1], sin * offset[..., 0] + cos * offset[..., 1]], -1)
    if mode == 'edge':
        length = math.hypot(*motion)
        normal = np.array([-motion[1] / length, motion[0] / length])
        return at + (PINCH * s * (offset @ normal))[..., None] * normal
    amount = PINCH if mode == 'pinch' else -PINCH
    return at + (amount * s)[..., None] * offset


def trace(mode, at, dabs):
    for dab in reversed(dabs):
        at = warp(mode, at, dab)
    return at


def jacobian(mode, at, dabs, step=1e-3):
    at = np.array(at, float)
    columns = [(trace(mode, at + axis * step, dabs) - trace(mode, at - axis * step, dabs)) / (2 * step) for axis in np.eye(2)]
    return np.stack(columns, -1)


def stroke(points, radius, hardness, strength):
    points = [np.array(p, float) for p in points]
    return [(b, b - a, radius, hardness, strength) for a, b in zip(points, points[1:])]


def sampling(lengths, budget):
    scale = max(max(lengths) / budget, math.sqrt(lengths[0] * lengths[1] / budget))
    level = min(max(math.ceil(math.log2(max(scale, 1))), 0), 8)
    count = [min(max(math.floor(length / 2 ** level + .5), 1), budget) for length in lengths]
    if count[0] * count[1] > budget:
        level = min(level + 1, 8)
        count = [min(max(math.floor(length / 2 ** level + .5), 1), budget) for length in lengths]
        count[1] = min(count[1], max(budget // count[0], 1))
    return level, count


def resample(row, shift):
    whole = math.floor(shift)
    part = shift - whole
    return (1 - part) * np.roll(row, whole) + part * np.roll(row, whole + 1)


def trace_diagram():
    s = Svg(880, 300, 'Composing dabs with the map', 'An output pixel is traced back through eight dabs, newest first, and the stored map gives the rest of the way. A pattern moved twelve times by half a pixel blurs when each dab resamples pixels and stays sharp when the map is composed.')
    s.rect(0, 0, 540, 300)
    s.head(20, 34, 'One chunk')
    radius, spacing = 84, 33
    angles = np.linspace(.5, -.42, 9)
    path = [np.array([116., 128.])]
    for angle in angles:
        path.append(path[-1] + spacing * np.array([math.cos(angle), math.sin(angle)]))
    dabs = stroke(path[:9], radius, .34, .82)
    for center, *_ in dabs:
        s.dot(*center, radius, 'pale', .3)
    s.add(f'<circle cx="{dabs[-1][0][0]:.1f}" cy="{dabs[-1][0][1]:.1f}" r="{radius}" {paint("none", "accent")} stroke-width="2.5"/>')
    start = dabs[-1][0] + np.array([12., -20.])
    points = [start]
    for dab in reversed(dabs):
        points.append(warp('push', points[-1], dab))
    s.path(polyline(points), 'hot', width=2.5)
    for point in points[1:-1]:
        s.dot(*point, 3.6, 'hot')
    s.dot(*points[0], 6, 'hot')
    end = points[-1]
    target = end + np.array([-8., 84.])
    s.arrow(f'M{end[0] - .9:.1f} {end[1] + 9:.1f}L{target[0] + 1.1:.1f} {target[1] - 11:.1f}', 'accent')
    s.dot(*end, 6, 'hot')
    s.dot(*target, 6, 'accent')
    s.math(start[0] + 13, start[1] + 6, '*x*')
    s.math(end[0] - 4, end[1] - 14, '*G*(*x*)', anchor='middle')
    s.math(target[0] + 14, target[1] + 6, '*F*′(*x*)')
    s.math((end[0] + target[0]) / 2 - 12, (end[1] + target[1]) / 2 + 5, '*u*', anchor='end')
    s.label(dabs[-1][0][0], dabs[-1][0][1] - radius - 12, 'Dab 8', 'middle')
    s.math(520, 276, '*F*′(*x*) = *G*(*x*) + *u*(*G*(*x*))', 17, 'end')

    s.rect(560, 0, 320, 300)
    s.head(580, 34, 'After 12 dabs')
    row = np.zeros(64)
    for index in (24, 25, 28, 30, 33, 34, 35):
        row[index] = 1
    feedback = row.copy()
    for _ in range(12):
        feedback = resample(feedback, .5)
    composed = resample(row, 6)
    side, gap = 19, 1.5
    for line, (name, values, first) in enumerate((('Start', row, 22), ('Pixels resampled', feedback, 28), ('Map composed', composed, 28))):
        y = 58 + line * 78
        s.label(580, y + 14, name)
        for index in range(16):
            x = 580 + index * (side - gap + .2)
            s.rect(x, y + 26, side - 3, 30, 'well', 4)
            value = values[first + index - 1]
            if value > .01:
                s.shape(((x, y + 26), (x + side - 3, y + 26), (x + side - 3, y + 56), (x, y + 56)), 'hot', 4, opacity=round(float(value), 3))
    s.save('liquify-trace.svg')


def contours(field, level, xs, ys):
    signs = field > level
    links = {}
    for j in range(len(ys) - 1):
        for i in range(len(xs) - 1):
            cell = signs[j:j + 2, i:i + 2]
            if cell.all() or not cell.any():
                continue
            corners = ((j, i), (j, i + 1), (j + 1, i + 1), (j + 1, i))
            hits = []
            for a, b in zip(corners, corners[1:] + corners[:1]):
                if signs[a] != signs[b]:
                    hits.append(tuple(sorted((a, b))))
            for a, b in zip(hits[::2], hits[1::2]):
                links.setdefault(a, []).append(b)
                links.setdefault(b, []).append(a)

    def place(edge):
        (aj, ai), (bj, bi) = edge
        t = (level - field[aj, ai]) / (field[bj, bi] - field[aj, ai])
        return xs[ai] + (xs[bi] - xs[ai]) * t, ys[aj] + (ys[bj] - ys[aj]) * t

    lines, unused = [], set(links)
    for ends in (1, 2):
        for first in sorted(links):
            if first not in unused or len(links[first]) != ends:
                continue
            chain, unused_now = [first], first
            unused.discard(first)
            while True:
                following = [n for n in links[unused_now] if n in unused]
                if not following:
                    break
                unused_now = following[0]
                unused.discard(unused_now)
                chain.append(unused_now)
            if ends == 2:
                chain.append(first)
            lines.append([place(edge) for edge in chain])
    return lines


def simplify(points, tolerance):
    if len(points) < 3:
        return points
    a, b = np.array(points[0]), np.array(points[-1])
    span = b - a
    length = np.hypot(*span)
    rest = np.array(points[1:-1]) - a
    away = np.abs(rest[:, 0] * span[1] - rest[:, 1] * span[0]) / length if length > 1e-9 else np.hypot(rest[:, 0], rest[:, 1])
    worst = int(away.argmax())
    if away[worst] <= tolerance:
        return [points[0], points[-1]]
    return simplify(points[:worst + 2], tolerance)[:-1] + simplify(points[worst + 1:], tolerance)


def runs(points, moved):
    pieces, current, state = [], [points[0]], None
    for a, b in zip(points, points[1:]):
        now = bool(moved((a[0] + b[0]) / 2, (a[1] + b[1]) / 2))
        if state is not None and now != state:
            pieces.append((state, current))
            current = [a]
        state = now
        current.append(b)
    pieces.append((state, current))
    return pieces


HALF_WIDE, HALF_TALL, RADIUS, PITCH = 80, 52, 42, 12.8


def grid_panel(s, x, y, mapping, outlines):
    xs, ys = np.linspace(-HALF_WIDE, HALF_WIDE, 121), np.linspace(-HALF_TALL, HALF_TALL, 79)
    grid = np.stack(np.meshgrid(xs, ys), -1)
    source = mapping(grid)
    moved = lambda px, py: np.hypot(*(mapping(np.array([[px, py]]))[0] - (px, py))) > .6
    paths = {True: [], False: []}
    for axis, limit in ((0, HALF_WIDE), (1, HALF_TALL)):
        for level in np.arange(-math.floor(limit / PITCH) * PITCH + .01, limit, PITCH):
            for line in contours(source[..., axis], level, xs, ys):
                for state, piece in runs(line, moved):
                    paths[state].append(polyline([(x + px, y + py) for px, py in simplify(piece, .15)]))
    s.path(''.join(paths[False]), 'mid', width=1.3)
    s.path(''.join(paths[True]), 'hot', width=1.6)
    for px, py, radius in outlines:
        s.add(f'<circle cx="{x + px:.1f}" cy="{y + py:.1f}" r="{radius}" {paint("none", "accent")} stroke-width="2"/>')


def liquify_hash(value):
    value = ((value ^ (value >> 16)) * 2146121005) & MASK
    value = ((value ^ (value >> 15)) * 2221713035) & MASK
    return value ^ (value >> 16)


def crystal_direction(px, py, seed, index):
    cell = [math.floor(px / 4) & MASK, math.floor(py / 4) & MASK]
    value = liquify_hash(cell[0] ^ liquify_hash(cell[1]) ^ seed ^ liquify_hash(index))
    return np.array([(liquify_hash(value ^ 2654435769) >> 8) / 2 ** 24, (liquify_hash(value ^ 2246822507) >> 8) / 2 ** 24])


def crystals_panel(s, x, y):
    side, pitch = 1.6, 8
    columns, rows = 101, 65
    center, radius = (columns / 2, rows / 2), RADIUS / side
    lines = lambda px, py: (px - columns // 2) % pitch == 0 or (py - rows // 2) % pitch == 0
    tones = {True: [], False: []}
    for row in range(rows):
        for column in range(columns):
            at = np.array([column + .5, row + .5])
            strength = float(influence(at, center, radius, .4, .7))
            offset = np.floor(24 * .6 * strength * (crystal_direction(column, row, 77, 3) - .5) + .5)
            if lines(column + offset[0], row + offset[1]):
                tones[bool(offset.any())].append((column, row))
    for moved, tone in ((False, 'mid'), (True, 'hot')):
        d = ''.join(f'M{x + (c - center[0]) * side:.4g} {y + (r - center[1]) * side:.4g}h{side}v{side}h-{side}z' for c, r in tones[moved])
        s.add(f'<path d="{d}" {paint(tone)}/>')
    s.add(f'<circle cx="{x}" cy="{y}" r="{RADIUS}" {paint("none", "accent")} stroke-width="2"/>')


def modes_diagram():
    wide, tall, gap = 205, 170, 20
    s = Svg(880, 2 * tall + gap, 'What each mode does', 'The brush influence against distance from the center, and a grid deformed by Push, Twirl, Pinch, Expand, Crystals, Edge and Reconstruct. Lines that moved are orange.')
    spot = lambda index: ((index % 4) * (wide + gap), (index // 4) * (tall + gap))
    for index, name in enumerate(('Influence', 'Push', 'Twirl', 'Pinch', 'Expand', 'Crystals', 'Edge', 'Reconstruct')):
        x, y = spot(index)
        s.rect(x, y, wide, tall)
        s.head(x + 20, y + 32, name)
    middle = lambda index: (spot(index)[0] + wide / 2, spot(index)[1] + 104)

    left, base, across, up = 42, 122, 116, 66
    s.path(f'M{left} {base}H{left + across + 14}', 'pale', width=1.5)
    s.path(f'M{left} {base}V{base - up - 14}', 'pale', width=1.5)
    hardness = .34
    s.path(polyline([(left, base - up), (left + across * hardness, base - up), (left + across, base)]), 'accent', width=2.5)
    s.math(left - 9, base - up + 5, '*k*', anchor='end')
    s.math(left + across + 20, base + 5, '*r*')
    s.path(f'M{left + across * hardness} {base + 8}V{base + 14}H{left + across}V{base + 8}', 'mid', width=1.5)
    s.math(left + across * (1 + hardness) / 2, base + 32, '*e*·*r*', anchor='middle')

    held = lambda count, strength, hardness: [(np.zeros(2), np.zeros(2), RADIUS, hardness, strength)] * count
    row = lambda first, last, count: [np.array([first + (last - first) * i / count, 0.]) for i in range(count + 1)]
    push = stroke(row(-24, 24, 8), RADIUS, .34, .82)
    grid_panel(s, *middle(1), lambda at: trace('push', at, push), [(24, 0, RADIUS)])
    grid_panel(s, *middle(2), lambda at: trace('twirl', at, held(3, .72, .22)), [(0, 0, RADIUS)])
    grid_panel(s, *middle(3), lambda at: trace('pinch', at, held(3, .5, .3)), [(0, 0, RADIUS)])
    grid_panel(s, *middle(4), lambda at: trace('expand', at, held(4, .5, .3)), [(0, 0, RADIUS)])
    crystals_panel(s, *(round(v) for v in middle(5)))
    edge = stroke(row(-36, 36, 10), RADIUS, .3, .5)
    grid_panel(s, *middle(6), lambda at: trace('edge', at, edge), [(36, 0, RADIUS)])
    twirled = held(3, .72, .22)
    restores = [((-30. + 6 * i, 14.), 26, .34, .5) for i in range(6)]

    def restored(at):
        kept = np.ones(at.shape[:-1])
        for center, radius, hardness, strength in restores:
            kept = kept * (1 - influence(at, center, radius, hardness, strength))
        return at + kept[..., None] * (trace('twirl', at, twirled) - at)

    grid_panel(s, *middle(7), restored, [(restores[-1][0][0], 14, 26)])
    s.save('liquify-modes.svg')


def folds_diagram():
    s = Svg(880, 306, 'Splitting a dab that would fold', 'Source position against output position along a Push. In one step the curve turns back and an orange band appears three times in the output. In five steps the curve always rises and the band appears once.')
    push, sharp = .6, .25
    profile = lambda at: np.clip((1 - np.abs(at)) / sharp, 0, 1)
    count = math.ceil(2 * push / sharp)
    positions = np.linspace(-1.5, 1.5, 3001)

    def traced(steps):
        at = positions.copy()
        for _ in range(steps):
            at = at - profile(at) * push / steps
        return at

    for card, (name, steps) in enumerate((('One step', 1), (f'{count} sub-steps', count))):
        x = card * 450
        s.rect(x, 0, 430, 306)
        source = traced(steps)
        slope = np.gradient(source, positions)
        least = float(slope.min())
        s.head(x + 20, 34, name, f'min det {least:.1g}' if least > 0 else f'min det {least:.2g}'.replace('-', '−'))
        left, top, wide, tall = x + 78, 60, 312, 176
        low, high = -1.5, 1.5
        across = lambda p: left + (p - low) / (high - low) * wide
        down = lambda p: top + tall - (p - low) / (high - low) * tall
        band = (-1.26, -1.14)
        bands = 15
        for index in range(bands):
            a, b = low + (high - low) * index / bands, low + (high - low) * (index + 1) / bands
            s.rect(left - 34, down(b) + 1, 18, down(a) - down(b) - 2, 'mid' if index % 2 else 'pale', 3)
        s.rect(left - 34, down(band[1]), 18, down(band[0]) - down(band[1]), 'hot', 3)
        s.shape(((left, down(band[1])), (left + wide, down(band[1])), (left + wide, down(band[0])), (left, down(band[0]))), 'hot', 2, opacity=.14)
        strip = top + tall + 24
        tones = np.floor((source - low) / (high - low) * bands).astype(int)
        inside = (source >= band[0]) & (source <= band[1])
        s.rect(left, strip, wide, 26, 'pale', 5)
        state = np.where(inside, -1, tones % 2)
        cuts = [0, *(np.flatnonzero(np.diff(state)) + 1), len(state)]
        for a, b in zip(cuts, cuts[1:]):
            tone = {-1: 'hot', 0: None, 1: 'mid'}[int(state[a])]
            start, stop = across(positions[a]), across(positions[min(b, len(positions) - 1)])
            if tone and stop - start > .6:
                s.rect(start, strip, stop - start, 26, tone, 3)
        s.path(polyline([(across(p), down(p)) for p in (low, high)]), 'mid', width=1.5, dash='3 5')
        falling = slope < 0
        cuts = [0, *(np.flatnonzero(np.diff(falling)) + 1), len(falling)]
        for a, b in zip(cuts, cuts[1:]):
            piece = [(across(p), down(q)) for p, q in zip(positions[a:b + 1], source[a:b + 1])]
            s.path(polyline(simplify(piece, .1)), 'hot' if falling[a] else 'accent', width=3)
        s.math(left + wide + 8, strip + 18, '*x*')
        s.math(left - 42, top + 14, '*g*', anchor='end')
    s.save('liquify-folds.svg')


def parallelogram(center, first, second):
    return [center + a * first + b * second for a, b in ((-.5, -.5), (.5, -.5), (.5, .5), (-.5, .5))]


def footprint_diagram():
    s = Svg(880, 320, 'From a map pixel to its samples', 'The 16 bytes of a map pixel. A footprint filled with six by two samples of a half-size level. A Pinch whose derivative is larger than its tile, shortened to fit.')
    s.rect(0, 0, 220, 320)
    s.head(20, 34, 'Map pixel', '16 B')
    words = ((lambda x, y: s.math(x, y, '*u*_{x}'), 'f32'), (lambda x, y: s.math(x, y, '*u*_{y}'), 'f32'),
             (lambda x, y: s.math(x, y, '∂*F*/∂*x*'), '2 × bf16'), (lambda x, y: s.math(x, y, '∂*F*/∂*y*'), '2 × bf16'))
    for index, (name, layout) in enumerate(words):
        top = 58 + index * 62
        s.rect(20, top, 180, 54, 'select' if index < 2 else 'warm', 11)
        name(34, top + 33)
        s.text(186, top + 32, layout, 14, 'ink', anchor='end')

    lean = .12
    edges = stroke([np.array([16. * i * math.cos(lean), 16. * i * math.sin(lean)]) for i in range(11)], 210, .3, .5)
    pinched = [(edges[5][0], np.zeros(2), 210, .3, .5)] * 3
    mapping = lambda at: trace('pinch', trace('edge', at, edges), pinched)
    pixel = edges[5][0] + np.array([-4., 6.])
    columns = np.stack([(mapping(pixel + axis * 1e-3) - mapping(pixel - axis * 1e-3)) / 2e-3 for axis in np.eye(2)], -1)
    lengths = [float(np.hypot(*columns[:, axis])) for axis in (0, 1)]
    level, count = sampling(lengths, 16)
    print('edge footprint', columns.round(2).tolist(), [round(v, 2) for v in lengths], level, count)
    s.rect(240, 0, 310, 320)
    s.head(260, 34, f'{count[0]} × {count[1]} samples', f'level {level}')
    cell = 2 ** level
    size = 26
    unit = size / cell
    middle = np.array([395., 184.])
    source = mapping(pixel)
    base = np.floor(source / cell) * cell
    anchor = middle - (source - base) * unit
    for row in range(-6, 6):
        for column in range(-6, 6):
            px, py = anchor[0] + column * size, anchor[1] + row * size
            if 258 <= px and px + size <= 534 and 54 <= py and py + size <= 306:
                s.rect(px + 1, py + 1, size - 2, size - 2, 'well', 4)
    corners = parallelogram(middle, columns[:, 0] * unit, columns[:, 1] * unit)
    s.shape(corners, 'hot', 3, 'hot', 2, opacity=.22)
    for row in range(count[1]):
        for column in range(count[0]):
            at = middle + unit * (columns[:, 0] * ((column + .5) / count[0] - .5) + columns[:, 1] * ((row + .5) / count[1] - .5))
            s.dot(*at, 4.2, 'hot')

    s.rect(570, 0, 310, 320)
    pinches = [(np.array([88.5, 88.5]), np.zeros(2), 64, .3, 1.)] * 18
    derivative = float(jacobian('pinch', [88.5, 88.5], pinches, 1e-5)[0, 0])
    unit = .74
    origin = np.array([628., 82.])
    place = lambda p: origin + np.array(p) * unit
    room = min(88.5, 256 - 88.5)
    fitted = min(derivative, 2 * room)
    level, count = sampling([fitted, fitted], 16)
    border = np.linspace(-.5, .5, 41)
    square = [np.array([88.5, 88.5]) + np.array(p) for p in
              [(t, -.5) for t in border] + [(.5, t) for t in border[1:]] + [(-t, .5) for t in border[1:]] + [(-.5, -t) for t in border[1:-1]]]
    mapped = trace('pinch', np.array(square), pinches)
    s.head(590, 34, f'{count[0]} × {count[1]} samples', f'level {level}')
    print('pinch', derivative, fitted, level, count, mapped.min(0), mapped.max(0))
    s.rect(*origin, 256 * unit, 256 * unit, 'select', 6)
    center = place([88.5, 88.5])
    s.shape(parallelogram(center, np.array([fitted * unit, 0]), np.array([0, fitted * unit])), 'none', 4, 'hot', 2.5)
    s.path(polyline([place(p) for p in mapped]) + 'Z', 'ink', width=2)
    side = derivative * unit / 2
    s.path(f'M{center[0] - side + 5:.1f} {center[1] - side:.1f}h{2 * side - 10:.1f}q5 0 5 5v{2 * side - 10:.1f}q0 5 -5 5h{-2 * side + 10:.1f}q-5 0 -5 -5v{-2 * side + 10:.1f}q0 -5 5 -5z', 'mid', width=1.8, dash='4 5')
    for row in range(count[1]):
        for column in range(count[0]):
            s.dot(*(center + fitted * unit * np.array([(column + .5) / count[0] - .5, (row + .5) / count[1] - .5])), 4.2, 'hot')
    s.save('liquify-footprint.svg')


def session_diagram():
    s = Svg(880, 320, 'A session in the undo history', 'Five undo steps. Push and Twirl share one starting image and add map tiles. Paint has no map. Pinch starts a new map over the pixels after Paint. Undo from Paint returns to the step that has the Twirl map.')
    s.rect(0, 0, 880, 320)
    names = ('Open', 'Push', 'Twirl', 'Paint', 'Pinch')
    edits = ({}, {(0, 1), (1, 1)}, {(1, 1), (1, 2), (2, 1), (2, 2)}, {(2, 0), (3, 0)}, {(2, 0), (2, 1), (3, 0), (3, 1)})
    maps = (None, edits[1], edits[1] | edits[2], None, edits[4])
    side, step = 19, 22
    lefts = [172 + index * 144 for index in range(5)]
    s.label(24, 98, 'Pixels')
    s.label(24, 190, 'Map')
    s.label(24, 282, 'Starting image')
    for index, (x, name) in enumerate(zip(lefts, names)):
        s.text(x, 38, name, 15, 'soft', 600)
        for row in range(3):
            for column in range(4):
                fresh = (column, row) in edits[index]
                s.rect(x + column * step, 60 + row * step, side, side, 'hot' if fresh else 'pale', 5)
                if maps[index] is None:
                    continue
                tone = 'accent' if (column, row) in edits[index] else 'select' if (column, row) in maps[index] else None
                if tone:
                    s.rect(x + column * step, 152 + row * step, side, side, tone, 5)
                else:
                    s.rect(x + column * step + .75, 152 + row * step + .75, side - 1.5, side - 1.5, 'none', 5, 'pale', 1.5)
    s.rect(lefts[1], 262, lefts[2] - lefts[1] + 85, 32, 'select', 10)
    s.text((lefts[1] + lefts[2] + 85) / 2, 283, 'Open', 14, 'ink', 600, 'middle')
    s.rect(lefts[4], 262, 85, 32, 'select', 10)
    s.text(lefts[4] + 42.5, 283, 'Paint', 14, 'ink', 600, 'middle')
    start, stop = lefts[3] + 42, lefts[2] + 96
    s.arrow(f'M{start} 142V171Q{start} 185 {start - 14} 185H{stop}', 'ink')
    s.text(start + 12, 176, 'Undo', 14, 'soft')
    s.save('liquify-session.svg')


if __name__ == '__main__':
    trace_diagram()
    modes_diagram()
    folds_diagram()
    footprint_diagram()
    session_diagram()
