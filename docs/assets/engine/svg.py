import math

import numpy as np

from kit import Svg, box, cubic, rounded

WIDTH = 880


def trace(points, closed=False):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in points) + ('Z' if closed else '')


def smooth(points):
    ring = []
    for i, p in enumerate(points):
        before, after = points[i - 1], points[(i + 1) % len(points)]
        reach = ((after[0] - before[0]) / 6, (after[1] - before[1]) / 6)
        ring.append((p, (p[0] - reach[0], p[1] - reach[1]), (p[0] + reach[0], p[1] + reach[1])))
    return [(a[0], a[2], b[1], b[0]) for a, b in zip(ring, ring[1:] + ring[:1])]


def closed_path(curves):
    (x, y), *_ = curves[0]
    return f'M{x:.1f} {y:.1f}' + ''.join(f'C{b[0]:.1f} {b[1]:.1f} {c[0]:.1f} {c[1]:.1f} {d[0]:.1f} {d[1]:.1f}' for _, b, c, d in curves) + 'Z'


def flat(curves, count=12):
    return [cubic(curve, k / count) for curve in curves for k in range(count)]


def inside(polygon, x, y):
    crossing = False
    for (ax, ay), (bx, by) in zip(polygon, polygon[1:] + polygon[:1]):
        if (ay > y) != (by > y) and x < ax + (y - ay) * (bx - ax) / (by - ay):
            crossing = not crossing
    return crossing


GRID = (28, 20)
SHAPES = {
    1: [(3, 12), (6, 9.5), (9.5, 12.5), (7.5, 17), (3.5, 16.5)],
    2: [(5, 3), (10, 2.5), (11, 6), (6, 7)],
    3: [(11, 9), (15, 6), (18, 10), (15.5, 14), (12, 13.5)],
    4: [(19.5, 2.5), (25, 3), (24.5, 7.5), (20.5, 6.5)],
    5: [(20, 13), (24, 11.5), (25.5, 15.5), (22, 17.5)],
}


def blurred(shape, deviation=1.1):
    polygon = flat(smooth(SHAPES[shape]))
    fine = 4
    columns, rows = GRID
    covered = np.array([[inside(polygon, (x + .5) / fine, (y + .5) / fine) for x in range(columns * fine)] for y in range(rows * fine)], float)
    covered = covered.reshape(rows, fine, columns, fine).mean((1, 3))
    reach = math.ceil(4 * deviation)
    kernel = np.exp(-np.arange(-reach, reach + 1) ** 2 / (2 * deviation ** 2))
    kernel /= kernel.sum()
    for axis in (0, 1):
        covered = np.apply_along_axis(lambda line: np.convolve(line, kernel, 'same'), axis, covered)
    return covered


def pixels(s, values, x, y, cell):
    for row, column in np.argwhere(values > .03):
        s.shape(box(x + column * cell + cell * .06, y + row * cell + cell * .06, cell * .88, cell * .88), 'hot', cell * .2, opacity=round(float(min(1, values[row, column] * 1.05)), 2))


def ink_box(values):
    rows, columns = np.nonzero(values > .03)
    return columns.min(), rows.min(), columns.max() + 1, rows.max() + 1


def drawn_shape(s, shape, x, y, cell):
    points = [(x + px * cell, y + py * cell) for px, py in SHAPES[shape]]
    s.path(closed_path(smooth(points)), 'accent', 'select', 1.75)
    for px, py in points:
        s.dot(px, py, 2.4, 'accent')


def parts():
    s = Svg(WIDTH, 326, 'Parts', 'A group of five shapes, the third with a filter. The third is copied into a small document, rendered at canvas size and cropped to a picture. The shapes before and after it become two vector layers, each with its own copy of the group.')
    middle, pitch = 178, 32
    s.rect(0, 0, 236, 326)
    s.head(20, 34, 'File')
    s.rect(20, middle - 3 * pitch - 12, 196, 24, 'select', 8)
    s.text(34, middle - 3 * pitch + 5, 'g', 15, 'ink', 600)
    s.path(f'M32 {middle - 2 * pitch - 16}V{middle + 2 * pitch + 10}', 'pale', width=2)
    for shape in range(1, 6):
        y = middle + (shape - 3) * pitch
        chosen = shape == 3
        s.rect(46, y - 12, 170, 24, 'warm' if chosen else 'well', 8)
        s.text(60, y + 5, str(shape), 15, 'ink', 600)
        if chosen:
            s.text(82, y + 5, 'filter f', 14, 'ink')
    s.rect(20, 272, 196, 24, 'well', 8)
    s.text(34, 289, 'defs', 14, 'ink')
    for x, name, tone in ((92, 'f', 'warm'), (132, 'p', 'card'), (172, 'q', 'card')):
        s.rect(x, 275, 34, 18, tone, 6)
        s.text(x + 17, 289, name, 14, 'ink', 600, 'middle')
    s.rect(260, 0, 292, 326)
    s.head(280, 34, 'Part')
    s.badge(352, 16, 50, 'CSS')
    s.badge(410, 16, 34, 'f', 'warm')
    s.badge(452, 16, 38, 'M')
    s.badge(498, 16, 34, '3', 'warm')
    values, cell = blurred(3), 9
    left, top = 280, 88
    s.rect(left, top, GRID[0] * cell, GRID[1] * cell, 'none', 10, 'mid')
    pixels(s, values, left, top, cell)
    x0, y0, x1, y1 = ink_box(values)
    s.rect(left + x0 * cell - 3, top + y0 * cell - 3, (x1 - x0) * cell + 6, (y1 - y0) * cell + 6, 'none', 8, 'hot', 2)
    s.text(left + GRID[0] * cell / 2, top + GRID[1] * cell + 26, 'canvas', 14, anchor='middle')
    s.rect(576, 0, 304, 326)
    s.head(596, 34, 'Layers')
    small = 4
    for index, (group, held) in enumerate(((True, (4, 5)), (False, (3,)), (True, (1, 2)))):
        y = 50 + index * 88
        s.rect(596, y, GRID[0] * small, GRID[1] * small, 'none', 8, 'mid')
        for shape in held:
            if shape == 3:
                pixels(s, values, 596, y, small)
            else:
                drawn_shape(s, shape, 596, y, small)
        x = 728
        if group:
            s.badge(x, y + 27, 34, 'g', 'select')
            x += 42
        for shape in held:
            s.badge(x, y + 27, 34, str(shape), 'warm' if shape == 3 else 'well')
            x += 42
    s.arrow(f'M224 {middle}H272', 'hot')
    s.arrow(f'M540 {middle}H588', 'hot')
    s.save('svg-parts.svg')


def turned(points, angle, about):
    c, k = math.cos(angle), math.sin(angle)
    return [(about[0] + x * c - y * k, about[1] + x * k + y * c) for x, y in points]


def around(x0, y0, x1, y1):
    return [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]


def effect():
    s = Svg(WIDTH, 312, 'Filter area', 'The canvas, the smallest box around it in the turned coordinates of the group, that box grown by four deviations of the blur, and the much larger area the file asks for.')
    s.rect(0, 0, 572, 312)
    center, angle = (286, 144), math.radians(-11)
    region = around(-236, -77, 232, 106)
    s.shape(turned(region, angle, center), 'well', 14, 'mid', 1.5)
    canvas = [(center[0] + x, center[1] + y) for x, y in around(-84, -50, 84, 50)]
    c, k = math.cos(-angle), math.sin(-angle)
    local = [((x - center[0]) * c - (y - center[1]) * k, (x - center[0]) * k + (y - center[1]) * c) for x, y in canvas]
    xs, ys = zip(*local)
    seen = (min(xs), min(ys), max(xs), max(ys))
    reach = 22
    grown = (seen[0] - reach, seen[1] - reach, seen[2] + reach, seen[3] + reach)
    (left, top), _, (right, bottom), _ = region
    area = (max(grown[0], left), max(grown[1], top), min(grown[2], right), min(grown[3], bottom))
    assert 2 * (area[2] - area[0]) * (area[3] - area[1]) < (right - left) * (bottom - top)
    s.shape(turned(around(*area), angle, center), 'warm', 10)
    s.path(rounded(turned(around(*grown), angle, center), 12), 'hot', width=2, dash='2 6')
    s.path(rounded(turned(around(*area), angle, center), 10), 'hot', width=2)
    s.shape(turned(around(*seen), angle, center), 'none', 8, 'accent', 1.75)
    s.shape(canvas, 'card', 8, 'accent', 2)
    s.text(center[0], center[1] + 6, 'canvas', 15, 'ink', 600, 'middle')
    ends = turned([(seen[2] + 1, 12), (grown[2] - 1, 12)], angle, center)
    s.path(trace(ends), 'hot', width=2)
    for x, y in (ends[0], ends[1]):
        tick = turned([(0, -5), (0, 5)], angle, (x, y))
        s.path(trace(tick), 'hot', width=2)
    label = turned([(grown[2] + 12, 17)], angle, center)[0]
    s.math(label[0], label[1], '4*σ*', 17)
    corner = turned([(region[3][0] + 16, region[3][1] - 14)], angle, center)[0]
    s.math(corner[0], corner[1], '*R*', 17)
    s.rect(596, 0, 284, 312)
    rows = (('accent', '*V* = canvas'), ('accent', '*V* ← *T*⁻¹(*V*)'), ('hot', '*V* ← *V* ± Σ *r*_{i}'), ('hot', '*A* = *R* ∩ *V*'))
    for index, (tone, value) in enumerate(rows):
        y = 66 + index * 60
        s.dot(626, y, 6, tone)
        s.math(650, y + 6, value, 20)
    s.save('svg-effect.svg')


def text():
    s = Svg(WIDTH, 356, 'Letter positions', 'Letters at the natural positions of the font above the positions stated in the file. The raw differences stay offset after a moved letter. With earlier kerns subtracted, only two letters differ, both by less than half an em.')
    s.rect(0, 0, WIDTH, 356)
    letters, size, scale, left = 'abcdefg', 48, 1.75, 176
    advances = [52, 56, 48, 56, 54, 36, 54]
    kerns = [0, 0, 0, 14, 0, -10, 0]
    natural = np.concatenate(([0], np.cumsum(advances)[:-1]))
    stated = natural + np.cumsum(kerns)
    place = lambda v: left + v * scale
    for y, name in ((60, 'Font'), (152, 'File')):
        s.label(28, y, name)
    s.math(28, 231, '*x* − *n*', 17)
    s.math(28, 300, '*δ*', 19)
    for letter, advance, n, x, kern, total in zip(letters, advances, natural, stated, kerns, np.cumsum(kerns)):
        width = advance * scale - 24
        moved = kern != 0
        s.rect(place(n), 30, width, 46, 'well', 10)
        s.text(place(n) + width / 2, 59, letter, 18, 'ink', 600, 'middle')
        s.path(f'M{place(n) + 5:.1f} 82L{place(x) + 5:.1f} 116', 'hot' if moved else 'mid', width=2)
        s.rect(place(x), 122, width, 46, 'warm' if moved else 'select', 10)
        s.text(place(x) + width / 2, 151, letter, 18, 'ink', 600, 'middle')
        for zero, value, tone in ((226, total, 'mid'), (294, kern, 'hot')):
            if value:
                high = abs(value) * scale
                s.rect(place(x), zero - high if value > 0 else zero, 22, high, tone, 5)
            else:
                s.dot(place(x) + 11, zero, 3.5, 'mid')
    half = size * scale / 2
    right = 836
    for edge in (294 - half, 294 + half):
        s.path(f'M{left - 6} {edge}H{right}', 'mid', width=1.5, dash='2 6')
    s.path(f'M{right - 10} {294 - half + 5}V{294 + half - 5}', 'soft', width=2)
    for edge, way in ((294 - half + 3, 1), (294 + half - 3, -1)):
        s.path(f'M{right - 15} {edge + 6 * way}L{right - 10} {edge}L{right - 5} {edge + 6 * way}', 'soft', width=2)
    s.math(right - 22, 300, '1 em', 16, 'end')
    s.save('svg-text.svg')


def gradient():
    s = Svg(WIDTH, 312, 'Fading gradients', 'The share of the second color along a gradient whose opacity falls to zero. SVG gives a parabola, two premultiplied stops give zero, and nine stops follow the parabola.')
    s.rect(0, 0, 428, 312)
    left, right, floor, tall = 40, 388, 262, 196
    curve = lambda u: u * (1 - u)
    place = lambda u, v: (left + (right - left) * u, floor - tall * v / .25)
    s.path(f'M{left} {floor}H{right}', 'pale', width=2)
    s.path(trace([place(u, curve(u)) for u in np.linspace(0, 1, 97)]), 'pale', width=11)
    count = math.ceil(math.sqrt(255 / 4))
    stops = np.linspace(0, 1, count + 1)
    s.path(trace([place(0, 0), place(1, 0)]), 'mid', width=3)
    s.path(trace([place(u, curve(u)) for u in stops]), 'hot', width=2.5)
    for u in stops:
        s.dot(*place(u, curve(u)), 5, 'hot')
    middle = place(.5, 0)[0]
    s.path(f'M{middle} {floor - 8}V{floor - tall + 12}', 'soft', width=2)
    for edge, way in ((floor - 8, -1), (floor - tall + 12, 1)):
        s.path(f'M{middle - 5} {edge + 6 * way}L{middle} {edge}L{middle + 5} {edge + 6 * way}', 'soft', width=2)
    s.math(middle + 14, floor - tall / 2 + 12, 'Δ*c* · Δ*α* / 4', 18)
    s.math(24, 36, '*c* · *α*', 18)
    s.math(right, floor + 28, '*t*', 18, 'end')
    s.rect(452, 0, 428, 312)
    cells, step = 23, 17
    at_stops = lambda values, u: float(np.interp(u, stops, values))
    rows = (
        ('SVG', lambda u: (1 - u) ** 2, curve),
        ('2 stops', lambda u: 1 - u, lambda u: 0),
        (f'{count + 1} stops', lambda u: at_stops((1 - stops) ** 2, u), lambda u: at_stops(curve(stops), u)),
    )
    for index, (name, first, second) in enumerate(rows):
        y = 24 + index * 94
        s.label(472, y + 12, name)
        for cell in range(cells):
            u = (cell + .5) / cells
            x = 472 + cell * step
            over, under = first(u), second(u)
            if under > .002:
                s.shape(box(x, y + 24, 14, 44), 'hot', 4, opacity=round(under / (1 - over), 3))
            s.shape(box(x, y + 24, 14, 44), 'accent', 4, opacity=round(over, 3))
    s.save('svg-gradient.svg')


def thumbnail(s, kind, x, y):
    if kind == 'path':
        ends = [(x + 4, y + 10), (x + 30, y - 9), (x + 56, y + 8)]
        s.path(f'M{ends[0][0]} {ends[0][1]}C{x + 10} {y - 12} {x + 20} {y - 12} {ends[1][0]} {ends[1][1]}S{x + 44} {y + 14} {ends[2][0]} {ends[2][1]}', 'accent', width=2.5)
        for px, py in ends:
            s.dot(px, py, 3.4, 'accent')
    elif kind == 'pixels':
        for row in range(4):
            for column in range(9):
                value = math.exp(-((column - 4) / 2.9) ** 2 - ((row - 1.5) / 1.35) ** 2)
                s.shape(box(x + 2 + column * 6.5, y - 13 + row * 6.5, 5.7, 5.7), 'hot', 1.5, opacity=round(value, 2))
    elif kind == 'letters':
        s.text(x + 30, y + 7, 'abc', 21, 'accent', 700, 'middle')
    elif kind == 'reads':
        s.path(f'M{x + 6} {y - 8}H{x + 54}', 'hot', width=3)
        for px in (x + 14, x + 30, x + 46):
            s.path(f'M{px} {y - 1}V{y + 11}M{px - 4} {y + 7}L{px} {y + 11}L{px + 4} {y + 7}', 'hot', width=2)


def export():
    s = Svg(WIDTH, 346, 'Export', 'Six layers. The fourth from the front reads what is below it, and becomes one picture together with everything under it. The three in front stay text, a picture and paths.')
    s.rect(0, 0, 428, 346)
    s.head(20, 34, 'Layers')
    s.rect(452, 0, 428, 346)
    s.head(472, 34, 'File')
    pitch, high, first = 48, 40, 52
    layers = (('letters', 'Text', 'text'), ('pixels', 'Paint', 'image'), ('path', 'Shapes', 'path'), ('reads', 'Adjustment', None), ('path', 'Shapes', None), ('pixels', 'Paint', None))
    for index, (kind, name, element) in enumerate(layers):
        y = first + index * pitch
        s.rect(20, y, 330, high, 'warm' if kind == 'reads' else 'well', 10)
        thumbnail(s, kind, 34, y + high / 2)
        s.text(112, y + 25, name, 15, 'ink', 600)
        if element:
            s.arrow(f'M362 {y + high / 2}H462')
            s.rect(472, y, 388, high, 'well', 10)
            thumbnail(s, kind, 486, y + high / 2)
            s.text(564, y + 25, f'&lt;{element}&gt;', 15, 'ink', 600)
    y = first + 3 * pitch
    tall = 2 * pitch + high
    s.path(f'M360 {y + 2}Q368 {y + 2} 368 {y + 10}V{y + tall / 2 - 8}Q368 {y + tall / 2} 376 {y + tall / 2}Q368 {y + tall / 2} 368 {y + tall / 2 + 8}V{y + tall - 10}Q368 {y + tall - 2} 360 {y + tall - 2}', 'hot', width=2)
    s.arrow(f'M380 {y + tall / 2}H462', 'hot')
    s.rect(472, y, 388, tall, 'warm', 10)
    thumbnail(s, 'pixels', 486, y + tall / 2)
    s.text(564, y + tall / 2 + 5, '&lt;image&gt;', 15, 'ink', 600)
    s.save('svg-export.svg')


if __name__ == '__main__':
    parts()
    effect()
    text()
    gradient()
    export()
