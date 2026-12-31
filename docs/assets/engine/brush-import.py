import math
import random

import numpy as np

from kit import Svg

WIDTH = 880
GRAPH = ((0, .08), (.34, .14), (.6, .84), (1, .92))


def trace(points):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in points)


def ellipse(s, x, y, rx, ry, fill, stroke, opacity=1, width=1.5):
    d = f'M{x - rx:.1f} {y}A{rx} {ry} 0 1 1 {x + rx:.1f} {y}A{rx} {ry} 0 1 1 {x - rx:.1f} {y}Z'
    if fill != 'none':
        s.path(d, 'none', fill, 0, opacity=opacity)
    s.path(d, stroke, width=width)


def measure(s, x0, x1, y, tone):
    s.path(f'M{x0:.1f} {y - 5}V{y + 5}M{x1:.1f} {y - 5}V{y + 5}M{x0:.1f} {y}H{x1:.1f}', tone, width=2)


def units():
    s = Svg(WIDTH, 300, 'Units', 'A flat tip spaced by half of its long side and by half of its short side, and a spray whose random particle sizes run up to a maximum.')
    s.rect(0, 0, 428, 300)
    s.head(20, 34, 'Spacing 50%', '.abr')
    long_side, short_side, left, right = 80, 24, 44, 300
    for y, base, tone, name in ((100, long_side, 'mid', 'of the\nlong side'), (212, short_side, 'hot', 'of the\nshort side')):
        step = base * .5
        x = left
        while x <= right:
            ellipse(s, x, y, short_side / 2, long_side / 2, tone, tone, .22)
            x += step
        measure(s, left, left + step, y + long_side / 2 + 16, 'ink')
        s.text(326, y - 4, name, 15, 'ink', 600)
    s.rect(452, 0, 428, 300)
    s.head(472, 34, 'Particle size', '.sut')
    width, particle, least = 190, 34, .4
    size = particle * (1 + least) / 2
    jitter = (1 - least) / (1 + least)
    cx, cy = 572, 158
    ellipse(s, cx, cy, width / 2, width / 2, 'none', 'mid')
    draw = random.Random(11)
    placed = []
    while len(placed) < 30:
        angle, radius = draw.random() * math.tau, draw.random() ** .5 * width / 2
        diameter = size * (1 + jitter * (2 * draw.random() - 1))
        x, y = cx + radius * math.cos(angle), cy + radius * math.sin(angle)
        if all(math.hypot(x - a, y - b) > (diameter + d) / 2 + 1 for a, b, d in placed):
            placed.append((x, y, diameter))
    for x, y, diameter in placed:
        s.dot(x, y, diameter / 2, 'hot', .8)
    measure(s, cx - width / 2, cx + width / 2, 270, 'mid')
    s.math(cx + width / 2 + 10, 275, '*W*', 15)
    x0, scale = 716, 4
    span = [x0 + particle * scale * v for v in (0, least, (1 + least) / 2, 1)]
    s.path(f'M{span[0]} 116H{span[3]}', 'pale', width=8)
    s.path(f'M{span[1]} 116H{span[3]}', 'hot', width=8)
    s.dot(span[2], 116, 8, 'ink')
    s.math(span[1], 94, '*mp*', 15, 'middle')
    s.math(span[2], 94, '*s*', 15, 'middle')
    s.math(span[3], 94, '*p*', 15, 'middle')
    s.math(x0, 166, '*s* = *p*(1 + *m*)/2', 16)
    s.math(x0, 194, '*j* = (1 − *m*)/(1 + *m*)', 16)
    s.math(x0, 222, 'reach = *W*/2*s*', 16)
    s.save('brush-import-units.svg')


def natural_cubic(points, at):
    xs, ys = np.array(points).T
    h = np.diff(xs)
    n = len(xs)
    system, target = np.eye(n), np.zeros(n)
    for i in range(1, n - 1):
        system[i, i - 1:i + 2] = h[i - 1], 2 * (h[i - 1] + h[i]), h[i]
        target[i] = 6 * ((ys[i + 1] - ys[i]) / h[i] - (ys[i] - ys[i - 1]) / h[i - 1])
    second = np.linalg.solve(system, target)
    i = np.clip(np.searchsorted(xs, at, 'right') - 1, 0, n - 2)
    a, b = (xs[i + 1] - at) / h[i], (at - xs[i]) / h[i]
    return np.clip(a * ys[i] + b * ys[i + 1] + ((a**3 - a) * second[i] + (b**3 - b) * second[i + 1]) * h[i] ** 2 / 6, 0, 1)


def midpoint_quadratic(points, at):
    points = np.array(points, float)
    n = len(points)
    middle = (points[:-1] + points[1:]) / 2
    piece = next((i for i in range(1, n - 1) if i == n - 2 or at <= middle[i][0]), n - 2)
    start = points[0] if piece == 1 else middle[piece - 1]
    end = points[-1] if piece == n - 2 else middle[piece]
    low, high = 0.0, 1.0
    for _ in range(40):
        t = (low + high) / 2
        value = (1 - t) ** 2 * start + 2 * t * (1 - t) * points[piece] + t * t * end
        low, high = (t, high) if value[0] < at else (low, t)
    return value[1]


def monotone_cubic(points, at):
    xs, ys = np.array(points, float).T
    h, slope = np.diff(xs), np.diff(ys) / np.diff(xs)
    tangent = np.zeros(len(xs))
    tangent[0], tangent[-1] = slope[0], slope[-1]
    for j in range(1, len(xs) - 1):
        a, b = slope[j - 1], slope[j]
        if a * b > 0:
            w0, w1 = 2 * h[j] + h[j - 1], h[j] + 2 * h[j - 1]
            tangent[j] = (w0 + w1) / (w0 / a + w1 / b)
    i = np.clip(np.searchsorted(xs, at, 'right') - 1, 0, len(xs) - 2)
    t = (at - xs[i]) / h[i]
    value = ((2 * t**3 - 3 * t**2 + 1) * ys[i] + (t**3 - 2 * t**2 + t) * h[i] * tangent[i]
             + (3 * t**2 - 2 * t**3) * ys[i + 1] + (t**3 - t**2) * h[i] * tangent[i + 1])
    return np.clip(value, np.minimum(ys[i], ys[i + 1]), np.maximum(ys[i], ys[i + 1]))


def curves():
    s = Svg(WIDTH, 280, 'Response curves', 'The same four points give a natural cubic spline, a quadratic B-spline that passes beside the inner points, and our monotone cubic.')
    at = np.linspace(0, 1, 201)
    samples = np.linspace(0, 1, 16)
    bent = [(x, midpoint_quadratic(GRAPH, x)) for x in samples]
    panels = (('Natural cubic', '.brush', natural_cubic(GRAPH, at), 'hot'),
              ('Quadratic', '.sut', np.array([midpoint_quadratic(GRAPH, x) for x in at]), 'hot'),
              ('Monotone cubic', 'ours', monotone_cubic(GRAPH, at), 'accent'))
    for card, (name, source, values, tone) in enumerate(panels):
        left = card * 300
        s.rect(left, 0, 280, 280)
        s.head(left + 20, 34, name, source)
        x0, y0, w, h = left + 34, 244, 216, 180
        s.path(f'M{x0} {y0 - h}V{y0}H{x0 + w}', 'mid', width=1.5)
        place = lambda x, y: (x0 + w * x, y0 - h * y)
        s.path(trace(place(x, y) for x, y in GRAPH), 'mid', width=1.5, dash='2 6')
        s.path(trace(place(x, y) for x, y in zip(at, values)), tone, width=3)
        if source == '.sut':
            for point in bent:
                s.dot(*place(*point), 3.6, 'hot')
        for point in GRAPH:
            x, y = place(*point)
            s.dot(x, y, 5.5, 'ink')
            s.dot(x, y, 3, 'card')
    s.save('brush-import-curves.svg')


def texture():
    s = Svg(WIDTH, 280, 'Texture', 'A tone line maps the picture to our grain, and the coverage lines of both formulas for a gain of 3 and a gain of 9.')
    s.rect(0, 0, 280, 280)
    s.head(20, 34, 'Picture to grain')
    top, bottom, w, h = 64, 230, 200, 166
    x0 = 50

    def frame(x, x_name, y_name):
        s.path(f'M{x} {top}V{bottom}H{x + w}', 'mid', width=1.5)
        s.math(x + w, bottom + 24, x_name, 15, 'end')
        s.math(x - 10, top + 10, y_name, 15, 'end')

    frame(x0, '*g*', '*G*')
    for gain, tone in ((3, 'hot'), (9, 'accent')):
        headroom = min(gain, 5) - 1
        s.path(trace(((x0, top), (x0 + w, bottom - h * (1 - 1 / headroom)))), tone, width=3)
    s.math(x0 + w, bottom - h * .5 + 24, '*r* = 3', 15, 'end')
    s.math(x0 + w, bottom - h * .75 - 25, '*r* = 9', 15, 'end')
    at = np.linspace(0, 1, 401)
    for card, (gain, tone) in enumerate(((3, 'hot'), (9, 'accent')), 1):
        left = card * 300
        x0 = left + 50
        s.rect(left, 0, 280, 280)
        s.head(left + 20, 34, 'Paint', f'<tspan font-style="italic">r</tspan> = {gain}')
        frame(x0, '*a*', '')
        headroom = min(gain, 5) - 1
        depth = headroom / 4
        for grain in (0, .5, 1) if gain == 3 else (0, 1):
            tone_out = 1 - grain / headroom
            ours = np.clip((1 + 4 * depth) * at - 4 * depth * (1 - tone_out), 0, 1)
            source = np.clip(gain * at - grain, 0, 1)
            if gain <= 5:
                assert np.allclose(ours, source)
            s.path(trace((x0 + w * a, bottom - h * v) for a, v in zip(at, ours)), tone, width=5, opacity=.55)
            s.path(trace((x0 + w * a, bottom - h * v) for a, v in zip(at, source)), 'ink', width=1.8, dash='5 5')
        s.math(x0 + w * (1.5 / min(gain, 5)) + 14, bottom - h * .5 + 5, '*g* = 1', 15)
    s.save('brush-import-texture.svg')


def nest(s, x, y, w, h, names):
    for depth, name in enumerate(names):
        s.rect(x, y, w, h, 'card' if depth % 2 else 'well', 14 - depth * 1.5, 'mid', 1.5)
        s.text(x + 12, y + 20, name, 14, 'ink', 600 if depth in (0, len(names) - 1) else 400)
        if depth < len(names) - 1:
            x, y, w, h = x + 9, y + 29, w - 18, h - 37
    return x, y, w, h


def rows(s, x, y, w, h):
    draw = random.Random(4)
    top = y + 32
    while top < y + h - 10:
        at = x + 12
        while at < x + w - 24:
            run = min(draw.choice((10, 18, 34, 56)), x + w - 12 - at)
            s.path(f'M{at + 3:.1f} {top}H{at + run - 5:.1f}', draw.choice(('hot', 'hot', 'mid')), width=6)
            at += run
        top += 13


def containers():
    s = Svg(WIDTH, 356, 'Containers', 'The containers around one picture in each kind of file. Every layer takes its declared size out of one budget before it is decoded.')
    files = (('.abr', ('sections', 'tip', 'RLE rows')), ('.sut', ('SQLite', 'blob', 'tar', 'layer chunks', 'SQLite', 'tiles')),
             ('.brushset', ('ZIP', 'Deflate', 'PNG', 'rows')))
    shares = (.2, .34, .17)
    bar, start = (20, 840), 0
    for card, ((name, layers), share) in enumerate(zip(files, shares)):
        left = card * 300
        s.rect(left, 0, 280, 286)
        s.head(left + 20, 34, name)
        x, y, w, h = nest(s, left + 20, 50, 240, 220, layers)
        if name == '.sut':
            for i in range(4):
                s.rect(x + 62 + i * 21, y + 9, 17, 17, 'hot' if i % 3 else 'warm', 4)
        else:
            rows(s, x, y, w, h)
    s.rect(0, 306, 880, 50, 'card', 16)
    s.label(20, 336, 'Budget')
    x0, w = 92, 768
    s.rect(x0, 322, w, 18, 'well', 9)
    at = x0
    for share, tone in zip(shares, ('hot', 'hot', 'hot')):
        s.rect(at, 322, w * share - 4, 18, tone, 9)
        at += w * share
    s.save('brush-import-containers.svg')


def pairs():
    s = Svg(WIDTH, 280, 'Second tip size', 'The second diameter plotted against the main one is a line with an offset. A ratio alone fits at one size only.')
    first, second, chosen = (20, 200), (60, 120), 110
    ratio = (second[1] - second[0]) / (first[1] - first[0])
    offset = second[1] - ratio * first[1]
    beside = lambda size: offset + ratio * size
    s.rect(0, 0, 428, 280)
    s.head(20, 34, 'Second size against main size')
    x0, y0, w, h, across, up = 56, 236, 320, 172, 220, 160
    s.path(f'M{x0} {y0 - h}V{y0}H{x0 + w}', 'mid', width=1.5)
    s.math(x0 - 10, y0 - h + 10, '*d*_{2}', 15, 'end')
    s.math(x0 + w, y0 + 24, '*d*_{1}', 15, 'end')
    place = lambda a, b: (x0 + w * a / across, y0 - h * b / up)
    held = beside(chosen) / chosen
    s.path(trace((place(0, 0), place(up / held, up))), 'mid', width=2, dash='5 6')
    s.path(trace(place(size, beside(size)) for size in first), 'hot', width=4)
    for size in (first[0], chosen, first[1]):
        s.dot(*place(size, beside(size)), 6, 'ink')
    s.math(x0 + 12, y0 - h * .62, '*d*_{2} = *o* + *k d*_{1}', 16)
    s.text(x0 + 96, y0 - 18, 'ratio alone', 15)
    s.rect(452, 0, 428, 280)
    s.head(472, 34, 'Along the size slider')
    scale, gap = .84, 28
    widths = [max(size, beside(size)) * scale for size in (first[0], chosen, first[1])]
    x = 452 + (428 - sum(widths) - 2 * gap) / 2
    for size, width in zip((first[0], chosen, first[1]), widths):
        middle = x + width / 2
        s.dot(middle, 156, beside(size) * scale / 2, 'hot', .55)
        ellipse(s, middle, 156, size * scale / 2, size * scale / 2, 'none', 'ink', width=2.5)
        x += width + gap
    s.save('brush-import-pairs.svg')


units()
curves()
texture()
containers()
pairs()
