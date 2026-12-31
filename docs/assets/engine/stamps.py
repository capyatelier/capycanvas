import math

import numpy as np

from kit import Svg

WIDTH = 880


def axes(s, x, y, w, h, x_name, y_name):
    s.path(f'M{x} {y - h}V{y}H{x + w}', 'mid', width=1.5)
    s.math(x + w + 8, y + 5, x_name, 15)
    s.math(x - 10, y - h + 6, y_name, 15, 'end')


def curve(xs, ys):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in zip(xs, ys))


def disc(s, x, y, r, opacity):
    s.dot(x, y, r, 'hot', opacity)


def lens_path(x1, x2, y, r):
    half = (x2 - x1) / 2
    lift = math.sqrt(r * r - half * half)
    middle = (x1 + x2) / 2
    return f'M{middle:.1f} {y - lift:.1f}A{r} {r} 0 0 1 {middle:.1f} {y + lift:.1f}A{r} {r} 0 0 1 {middle:.1f} {y - lift:.1f}Z'


def uniform_step(s, w, c):
    return s + w * (c - s) if c > s else s


def gradual_step(s, w):
    return s + w * (1 - s) ** 2


def flow_step(s, w):
    return s + w * (1 - s)


def order():
    s = Svg(WIDTH, 236, 'Stamp order', 'The same two capped stamps leave different paint where they overlap, depending on which comes first. A chart shows how four rules build up.')
    first, second = ('A', 1.0, .5), ('B', .5, 1.0)
    for card, (one, two) in enumerate(((first, second), (second, first))):
        left = card * 300
        s.rect(left, 0, 280, 236)
        s.head(left + 20, 34, f'{one[0]}, then {two[0]}')
        alone = {name: uniform_step(0, w, c) for name, w, c in (one, two)}
        both = uniform_step(alone[one[0]], two[1], two[2])
        y, r, xa, xb = 122, 58, left + 104, left + 176
        lens = lens_path(xa, xb, y, r)
        clip = f'without{card}'
        s.add(f'<mask id="{clip}" maskUnits="userSpaceOnUse" x="{left}" y="0" width="280" height="236"><rect x="{left}" width="280" height="236" fill="white"/><path d="{lens}" fill="black"/></mask>')
        s.add(f'<g mask="url(#{clip})">')
        disc(s, xa, y, r, alone['A'])
        disc(s, xb, y, r, alone['B'])
        s.add('</g>')
        s.path(lens, 'none', 'hot', 0, opacity=both)
        for x in (xa, xb):
            s.path(f'M{x - r} {y}A{r} {r} 0 1 1 {x + r} {y}A{r} {r} 0 1 1 {x - r} {y}Z', 'ink', width=1.5)
        s.label(xa - 34, y + 5, 'A', 'middle')
        s.label(xb + 34, y + 5, 'B', 'middle')
        s.label(left + 140, y + 5, f'{both:g}', 'middle')
        s.math(left + 140, 214, f'*s* = {alone[one[0]]:g} → {both:g}', 16, 'middle')
    s.rect(600, 0, 280, 236)
    s.head(620, 34, 'Rules')
    x0, y0, w, h, count = 640, 200, 150, 140, 16
    axes(s, x0, y0, w, h, '', '*s*')
    s.math(x0 + w, y0 + 22, '*n*', 15, 'end')
    rules = (('Flow', lambda v: flow_step(v, .2), 'hot'), ('Gradual', lambda v: gradual_step(v, .2), 'accent'),
             ('Uniform', lambda v: uniform_step(v, .2, .5), 'ink'), ('Max', lambda v: max(v, .2), 'mid'))
    for name, step, tone in rules:
        values = [0.0]
        for _ in range(count):
            values.append(step(values[-1]))
        end = y0 - h * values[-1]
        s.path(curve([x0 + w * i / count for i in range(count + 1)], [y0 - h * v for v in values]), tone, width=2.5)
        s.text(x0 + w + 9, end + 5, name, 14, 'ink')
    s.save('stamps-order.svg')


def stamp_geometry(center, radii, angle):
    cos, sin = math.cos(angle), math.sin(angle)
    return dict(center=center, radii=radii, angle=angle, ax=(cos / radii[0], sin / radii[0]), ay=(-sin / radii[1], cos / radii[1]))


def bounding_tiles(stamp, size, columns, rows, ink):
    (cx, cy), (rx, ry), angle = stamp['center'], (stamp['radii'][0] * ink[2], stamp['radii'][1] * ink[3]), stamp['angle']
    cos, sin = abs(math.cos(angle)), abs(math.sin(angle))
    hx, hy = rx * cos + ry * sin + 1, rx * sin + ry * cos + 1
    x0, x1 = int((cx - hx) // size), int(math.ceil((cx + hx) / size))
    y0, y1 = int((cy - hy) // size), int(math.ceil((cy + hy) / size))
    return [(x, y) for y in range(max(y0, 0), min(y1, rows)) for x in range(max(x0, 0), min(x1, columns))]


def reaches(stamp, tile, size, local):
    (cx, cy), (ax0, ax1), (ay0, ay1) = stamp['center'], stamp['ax'], stamp['ay']
    mx, my, half = (tile[0] + .5) * size - cx, (tile[1] + .5) * size - cy, size / 2
    u, ru = mx * ax0 + my * ax1, half * (abs(ax0) + abs(ax1))
    v, rv = mx * ay0 + my * ay1, half * (abs(ay0) + abs(ay1))
    return u + ru >= local[0] and u - ru <= local[2] and v + rv >= local[1] and v - rv <= local[3]


def tiles():
    size, columns, rows, cell = 64, 6, 5, 48
    ink, radius = (-1.0, -.3, 1.0, .3), 116
    stamps = [stamp_geometry(center, (radius, radius), math.radians(turn)) for center, turn in (((140, 206), -46), ((190, 164), -40), ((240, 126), -34))]
    scores = {}
    for side in (16, 32, 64):
        scores[side] = sum(len(bounding_tiles(stamp, side, 384 // side, 320 // side, ink)) * (side * side + 512) for stamp in stamps)
    assert min(scores, key=scores.get) == size, scores
    boxed, runs = set(), {}
    for index, stamp in enumerate(stamps, 1):
        for tile in bounding_tiles(stamp, size, columns, rows, ink):
            boxed.add(tile)
            if reaches(stamp, tile, size, ink):
                runs.setdefault(tile, []).append(index)
    s = Svg(WIDTH, 316, 'Binning stamps', 'Three rotated stamps over 64 pixel tiles. Each tile the ink reaches has its own run of records in stroke order.')
    s.rect(0, 0, 336, 316)
    s.head(20, 34, 'Tiles', '64 px')
    left, top, chosen = 24, 54, (2, 2)
    for y in range(rows):
        for x in range(columns):
            tone = 'accent' if (x, y) == chosen else 'select' if (x, y) in runs else 'well'
            culled = (x, y) in boxed and (x, y) not in runs
            s.rect(left + x * cell + 2, top + y * cell + 2, cell - 4, cell - 4, tone, 8, 'mid' if culled else 'none', 2)
    scale = cell / size
    for index, stamp in enumerate(stamps, 1):
        cx, cy = left + stamp['center'][0] * scale, top + stamp['center'][1] * scale
        length, thick = 2 * radius * scale, 2 * radius * ink[3] * scale
        cos, sin = math.cos(stamp['angle']), math.sin(stamp['angle'])
        corner = [(cx + cos * u * length / 2 - sin * v * thick / 2, cy + sin * u * length / 2 + cos * v * thick / 2)
                  for u, v in ((-1, -1), (1, -1), (1, 1), (-1, 1))]
        s.shape(corner, 'hot', 12, 'hot', 2.5, .3)
    for index, stamp in enumerate(stamps, 1):
        cx, cy = left + stamp['center'][0] * scale, top + stamp['center'][1] * scale
        s.dot(cx, cy, 11, 'hot')
        s.text(cx, cy + 5, str(index), 14, 'on', 700, 'middle')
    s.rect(356, 0, 524, 192)
    s.head(376, 34, 'Records')
    chip, gap, limit, x, y = 26, 14, 860, 376, 56
    for tile in sorted(runs, key=lambda t: (t[1], t[0])):
        run = runs[tile]
        if x + len(run) * chip > limit:
            x, y = 376, y + 42
        live = tile == chosen
        s.rect(x, y, len(run) * chip, 28, 'accent' if live else 'well', 8)
        for place, index in enumerate(run):
            s.text(x + (place + .5) * chip, y + 19, str(index), 14, 'on' if live else 'ink', 600, 'middle')
        x += len(run) * chip + gap
    last = y
    s.rect(356, 212, 524, 104)
    s.math(376, 269, '*s*', 17)
    x = 408
    for index in runs[chosen]:
        s.arrow(f'M{x - 14} 264H{x + 14}')
        s.rect(x + 20, 250, 28, 28, 'accent', 8)
        s.text(x + 34, 269, str(index), 14, 'on', 600, 'middle')
        x += 68
    s.arrow(f'M{x - 14} 264H{x + 58}', 'hot')
    s.rect(x + 68, 242, 44, 44, 'hot', 9)
    s.label(x + 128, 269, 'one write')
    s.save('stamps-tiles.svg')
    return scores, len(boxed) , {k: v for k, v in runs.items()}, last


def buffer():
    s = Svg(WIDTH, 334, 'The stroke buffer', 'The stroke lives in 64 pixel slots above an unchanged layer page until the pen lifts. Bars show the size of one slot in each format.')
    s.rect(0, 0, 420, 334)
    cell, touched = 24, {(0, 3), (0, 2), (1, 2), (1, 1), (2, 1), (2, 0), (3, 0), (1, 3), (3, 1)}

    def page(x, y, tone_of):
        for row in range(4):
            for column in range(4):
                tone, stroke = tone_of(column, row)
                s.rect(x + column * cell + 1, y + row * cell + 1, cell - 2, cell - 2, tone, 5, stroke, 1.5)

    s.head(20, 34, 'Painting')
    s.head(20, 204, 'Pen up')
    top, low = 50, 220
    page(20, top, lambda c, r: ('mid', 'none'))
    s.label(128, top + 53, '+', 'middle')
    page(140, top, lambda c, r: ('hot', 'none') if (c, r) in touched else ('well', 'none'))
    s.arrow(f'M248 {top + 48}H290', 'accent')
    page(302, top, lambda c, r: ('hot', 'none') if (c, r) in touched else ('mid', 'none'))
    s.text(68, top + 116, 'Page', 14, 'soft', anchor='middle')
    s.text(188, top + 116, 'Slots', 14, 'soft', anchor='middle')
    s.text(350, top + 116, 'Screen', 14, 'soft', anchor='middle')
    page(20, low, lambda c, r: ('pale', 'none'))
    s.arrow(f'M128 {low + 48}H290', 'hot')
    page(302, low, lambda c, r: ('hot', 'none') if (c, r) in touched else ('mid', 'none'))
    s.text(209, low + 36, 'swap', 14, 'soft', anchor='middle')
    s.rect(440, 0, 440, 334)
    s.head(460, 34, 'One slot')
    rows = (('Coarse', 32 * 32 * 2), ('Coarse × 4', 32 * 32 * 8), ('Coverage', 64 * 64 * 2), ('Color', 64 * 64 * 8), ('HDR', 64 * 64 * 8), ('Float', 64 * 64 * 16))
    for index, (name, size) in enumerate(rows):
        y = 56 + index * 43
        s.text(488, y + 18, name, 15, 'ink', 600)
        length = size / 65536 * 206
        s.rect(586, y, length, 26, 'hot', 7)
        s.text(586 + length + 10, y + 18, f'{size // 1024} KiB')
    s.arrow('M468 62V296')
    s.save('stamps-buffer.svg')


ANCHORS = np.array([0, 1 / 3, 2 / 3, 1])
LEBESGUE, ETA, EPS = 1.632, .5 / 65535, 2.0 ** -24


def coverage(flow, count, depth, grain):
    return 1 - (1 - flow * (1 - depth + depth * grain)) ** count


def cubic_through(values, grain):
    total = 0
    for i, node in enumerate(ANCHORS):
        weight = 1
        for j, other in enumerate(ANCHORS):
            if i != j:
                weight = weight * (grain - other) / (node - other)
        total = total + values[i] * weight
    return total


def flow_bound(flow, gradient, magnification, pitch, count, side, extent):
    radius = side * magnification / 2
    space = pitch / math.sqrt(2) * count * flow * gradient / magnification
    coordinate = math.sqrt(2) * (4 + extent / radius + 1) * EPS * side
    sample = count * flow * ((math.sqrt(2) / 16 + coordinate) * gradient + 1 / 510)
    arithmetic = count * (ETA + EPS) + 16 * count * EPS + count * ETA
    return space, 2 * sample + arithmetic + .15 / 255


def coarse():
    s = Svg(WIDTH, 280, 'The coarse grid', 'Grid points every four pixels, coverage against paper grain with four stored values, and the error bound rising stamp by stamp to its budget.')
    s.rect(0, 0, 280, 280)
    s.head(20, 34, 'Grid', '4 px')
    cell, left, top, cells = 13, 36, 52, 16
    target = (7, 8)
    for y in range(cells):
        for x in range(cells):
            s.rect(left + x * cell + .75, top + y * cell + .75, cell - 1.5, cell - 1.5, 'hot' if (x, y) == target else 'well', 3)
    px, py = left + (target[0] + .5) * cell, top + (target[1] + .5) * cell
    column, row = math.floor((target[0] + .5) / 4 - .5), math.floor((target[1] + .5) / 4 - .5)
    for y in range(4):
        for x in range(4):
            gx, gy = left + (x * 4 + 2) * cell, top + (y * 4 + 2) * cell
            near = x in (column, column + 1) and y in (row, row + 1)
            if near:
                s.path(f'M{gx} {gy}L{px} {py}', 'accent', width=2)
    for y in range(4):
        for x in range(4):
            gx, gy = left + (x * 4 + 2) * cell, top + (y * 4 + 2) * cell
            near = x in (column, column + 1) and y in (row, row + 1)
            s.dot(gx, gy, 5.5, 'accent' if near else 'mid')
    s.rect(px - cell / 2 + .75, py - cell / 2 + .75, cell - 1.5, cell - 1.5, 'hot', 3)

    s.rect(300, 0, 280, 280)
    s.head(320, 34, 'Grain')
    flow, count, depth = .05, 16, 1.0
    x0, y0, w, h, high = 344, 232, 196, 172, .6
    axes(s, x0, y0, w, h, '*g*', '*s*')
    grain = np.linspace(0, 1, 61)
    exact = coverage(flow, count, depth, grain)
    stored = coverage(flow, count, depth, ANCHORS)
    fitted = cubic_through(stored, grain)
    to_x, to_y = (lambda g: x0 + w * g), (lambda v: y0 - h * v / high)
    s.path(f'M{to_x(0)} {to_y(0)}L{to_x(1):.1f} {to_y(exact[-1]):.1f}', 'mid', width=2, dash='2 6')
    s.path(curve(to_x(grain), to_y(fitted)), 'hot', width=3)
    s.math(to_x(.62), to_y(.62 * exact[-1]) + 34, '*g*·*s*(1)', 15)
    for g, value in zip(ANCHORS, stored):
        s.dot(to_x(g), to_y(value), 6, 'accent')
    for name, g in (('0', 0), ('⅓', 1 / 3), ('⅔', 2 / 3), ('1', 1)):
        s.text(to_x(g), y0 + 22, name, 14, 'soft', anchor='middle')

    s.rect(600, 0, 280, 280)
    s.head(620, 34, 'Error bound')
    gradient, magnification, pitch, strength = math.pi / 256, 8, 4, .05
    counts = np.arange(0, 21)
    budget = 2 / 255
    parts = [flow_bound(strength, gradient, magnification, pitch, n, 256, 4096) if n else (0, .15 / 255) for n in counts]
    totals = [sum(part) for part in parts]
    limit = max(n for n, total in zip(counts, totals) if total <= budget)
    x0, y0, w, h, high = 624, 232, 224, 172, budget * 1.5
    bar = w / 21
    for n, total in zip(counts, totals):
        if n == 0:
            continue
        over = n > limit
        height = h * min(total, high) / high
        s.rect(x0 + (n - .5) * bar + 1, y0 - height, bar - 2, height, 'pale' if over else 'accent', 3)
    line = y0 - h * budget / high
    s.path(f'M{x0} {line:.1f}H{x0 + w}', 'hot', width=2.5)
    s.text(x0, line - 9, '2/255', 15, 'ink', 600)
    s.path(f'M{x0} {y0 + .75}H{x0 + w}', 'mid', width=1.5)
    s.math(x0 + w, y0 + 22, '*n*', 15, 'end')
    s.save('stamps-coarse.svg')
    naive = np.max(np.abs(exact - grain * exact[-1]))
    return dict(limit=int(limit), naive_error=naive * 255, cubic_error=np.max(np.abs(exact - fitted)) * 255, totals=[round(t * 255, 3) for t in totals])


def preview():
    slot, coarse_slot, fine = 64, 256, 13
    unit, columns, rows, left, top = fine / slot, 64, 16, 24, 56
    height = top + rows * fine + 24
    s = Svg(WIDTH, height, 'Preview at display resolution', 'Painted stamps fill many 64 pixel slots at full resolution. The predicted end of the stroke fills a few slots, each covering 256 pixels.')
    s.rect(0, 0, WIDTH, height)
    radius = 330
    path = [(400 + t * 3320, 512 - 130 * math.sin(t * math.pi * 1.8)) for t in np.linspace(0, 1, 34)]
    painted, predicted = path[:25], path[25:]

    def covered(centers, side):
        found = set()
        for cx, cy in centers:
            for y in range(int((cy - radius) // side), int((cy + radius) // side) + 1):
                for x in range(int((cx - radius) // side), int((cx + radius) // side) + 1):
                    dx = max(x * side - cx, cx - (x + 1) * side, 0)
                    dy = max(y * side - cy, cy - (y + 1) * side, 0)
                    if dx * dx + dy * dy < radius * radius:
                        found.add((x, y))
        return found

    full, small = covered(painted, slot), covered(predicted, coarse_slot)
    big = fine * 4
    s.head(left, 34, 'Painted', '1:1')
    s.head(left + min(x for x, y in small) * big, 34, 'Predicted', '1:4')
    hidden = {(x * 4 + dx, y * 4 + dy) for x, y in small for dx in range(4) for dy in range(4)}
    for y in range(rows):
        for x in range(columns):
            if (x, y) not in hidden:
                s.rect(left + x * fine + .75, top + y * fine + .75, fine - 1.5, fine - 1.5, 'hot' if (x, y) in full else 'well', 3)
    for x, y in sorted(small):
        s.rect(left + x * big + 1, top + y * big + 1, big - 2, big - 2, 'accent', 8)
    for cx, cy in path[::3]:
        r, x, y = radius * unit, left + cx * unit, top + cy * unit
        s.path(f'M{x - r:.1f} {y:.1f}A{r:.1f} {r:.1f} 0 1 1 {x + r:.1f} {y:.1f}A{r:.1f} {r:.1f} 0 1 1 {x - r:.1f} {y:.1f}Z', 'on', width=1.5, opacity=.75)
    s.save('stamps-preview.svg')
    return len(full), len(small)


order()
print(tiles())
buffer()
print(coarse())
print(preview())
