#!/usr/bin/env python3
"""Write the points that the mapping steps in section 10 of docs/development/text-format-spec.md give.

Written from that text alone. Each step line adds a step, the lines after it hold a source point and
its mapped point. "cut" marks a point beyond the horizon and the place of a caret there. The arithmetic
is exact, except pi and the sines, which carry 160 bits.
"""
from fractions import Fraction as F
from pathlib import Path

TABLE = Path(__file__).parents[2] / 'crates/layer-core/src/authored/vector/map_reference.tsv'
BITS = 1 << 160
STYLES = ('arc', 'arc_lower', 'arc_upper', 'arch', 'bulge', 'shell_lower', 'shell_upper', 'flag', 'wave',
          'fish', 'rise', 'fisheye', 'inflate', 'squeeze', 'twist')
INNER = [(i, j) for j in (1, 2) for i in (1, 2)]


def rounded(value):
    return F(round(value * BITS), BITS)


def series(first, ratio):
    total, term, n = F(0), F(first), 0
    while abs(term) * BITS > 1:
        total, n = total + term, n + 1
        term = rounded(term * ratio(n))
    return total


def arctan_inverse(n):
    return series(F(1, n), lambda k: F(-(2 * k - 1), (2 * k + 1) * n * n))


PI = 4 * (4 * arctan_inverse(5) - arctan_inverse(239))


def sin(a):
    return rounded(series(a, lambda k: -a * a / (2 * k * (2 * k + 1))))


def cos(a):
    return rounded(series(1, lambda k: -a * a / ((2 * k - 1) * 2 * k)))


def lerp(a, b, t):
    return tuple(p + (q - p) * t for p, q in zip(a, b))


def bernstein(t):
    return (1 - t) ** 3, 3 * t * (1 - t) ** 2, 3 * t * t * (1 - t), t ** 3


def patch(controls, u, v):
    across, down = bernstein(u), bernstein(v)
    return tuple(sum(controls[j][i][axis] * across[i] * down[j] for j in range(4) for i in range(4)) for axis in (0, 1))


def circle(b):
    theta = abs(b) * PI / 2
    return theta, 1 / (2 * sin(theta)), F(4, 3) * sin(theta / 2) / cos(theta / 2), -1 if b > 0 else 1


def straight(y):
    return [(F(i, 3), y) for i in range(4)]


def edge(y, b, h):
    if abs(b) < F(1, 10 ** 9):
        return straight(y)
    theta, r, k, s = circle(b)
    x, lift = k * r * cos(theta), s * k * r * sin(theta) / h
    return [(F(0), y), (x, y + lift), (1 - x, y + lift), (F(1), y)]


def arc(b, h):
    if abs(b) < F(1, 10 ** 9):
        return [straight(F(j, 3)) for j in range(4)]
    theta, r, k, s = circle(b)
    center = h + r * cos(theta) if b > 0 else -r * cos(theta)

    def row(v):
        d = r + h * (1 - v) if b > 0 else r + h * v
        place = lambda a: (F(1, 2) + d * sin(a), (center + s * d * cos(a)) / h)
        along = lambda a: (cos(a), -s * sin(a) / h)
        left, right = place(-theta), place(theta)
        return [left, tuple(p + k * d * t for p, t in zip(left, along(-theta))),
                tuple(p - k * d * t for p, t in zip(right, along(theta))), right]
    return [row(F(j, 3)) for j in range(4)]


def blend(top, bottom):
    return [[lerp(top[i], bottom[i], F(j, 3)) for i in range(4)] for j in range(4)]


def bent(style, b, h):
    grid = [straight(F(j, 3)) for j in range(4)]

    def move(i, j, dx, dy):
        grid[j][i] = grid[j][i][0] + dx, grid[j][i][1] + dy

    if style == 'arc':
        return arc(b, h)
    if style == 'arc_lower':
        return blend(grid[0], edge(F(1), -b, h))
    if style == 'arc_upper':
        return blend(edge(F(0), b, h), grid[3])
    if style == 'arch':
        return [edge(F(j, 3), b, h) for j in range(4)]
    if style == 'bulge':
        return blend(edge(F(0), b, h), edge(F(1), -b, h))
    if style == 'shell_lower':
        source = arc(-b, h)
        grid[3], grid[2][0], grid[2][3] = source[3], source[2][0], source[2][3]
    elif style == 'shell_upper':
        source = arc(b, h)
        grid[0], grid[1][0], grid[1][3] = source[0], source[1][0], source[1][3]
    elif style in ('flag', 'fish'):
        for j in range(4):
            by = -2 * b if style == 'flag' else (F(4 * j, 3) - 2) * b
            move(1, j, 0, by)
            move(2, j, 0, -by)
    elif style == 'wave':
        for j in (1, 2):
            move(1, j, 0, 4 * b / 3)
            move(2, j, 0, -4 * b / 3)
    elif style == 'rise':
        for j in range(4):
            move(0, j, 0, 2 * b)
            move(1, j, 0, 2 * b)
    elif style == 'fisheye':
        for i, j in INNER:
            move(i, j, (2 * i - 3) * 2 * b / 3, (2 * j - 3) * 2 * b / 3)
    elif style in ('inflate', 'squeeze'):
        a = 1 if style == 'inflate' else -1
        for n in (1, 2):
            move(n, 0, 0, -b / 3)
            move(n, 3, 0, b / 3)
            move(0, n, -a * b / 3, 0)
            move(3, n, a * b / 3, 0)
        for i, j in INNER:
            move(i, j, a * (2 * i - 3) * b / 9, (2 * j - 3) * b / 9)
    elif style == 'twist':
        ways = [(1, 0), (0, 1), (0, -1), (-1, 0)] if b >= 0 else [(0, 1), (-1, 0), (1, 0), (0, -1)]
        for (i, j), (x, y) in zip(INNER, ways):
            move(i, j, abs(b) * x, abs(b) * y)
    return grid


def distorted(grid, hd, vd):
    def scaled(ends, point, by):
        middle = lerp(*ends, F(1, 2))
        return tuple((p - m) * by for p, m in zip(point, middle))

    top = [scaled((grid[0][0], grid[0][3]), point, -vd) for point in grid[0]]
    bottom = [scaled((grid[3][0], grid[3][3]), point, vd) for point in grid[3]]
    grid = [[tuple(p + d for p, d in zip(grid[j][i], lerp(top[i], bottom[i], F(j, 3)))) for i in range(4)] for j in range(4)]
    return [[tuple(p + d for p, d in zip(grid[j][i], scaled((grid[0][i], grid[3][i]), grid[j][i], hd * (F(2 * i, 3) - 1))))
             for i in range(4)] for j in range(4)]


def bend(style, vertical, b, hd, vd, x, y, width, height):
    b, hd, vd, x, y, width, height = map(F, (b, hd, vd, x, y, width, height))
    h = height / width
    grid = distorted(bent(STYLES[style - 1], b, 1 / h if vertical else h), *((vd, hd) if vertical else (hd, vd)))
    if vertical:
        grid = [[grid[i][j][::-1] for i in range(4)] for j in range(4)]

    def step(point):
        u, v = patch(grid, (point[0] - x) / width, (point[1] - y) / height)
        return (x + u * width, y + v * height), False
    return step


def perspective(x, y, width, height, *corners):
    x, y, width, height = map(F, (x, y, width, height))
    p, q, r, s = [tuple(map(F, corners[n:n + 2])) for n in range(0, 8, 2)]
    a, b = [[f - g for f, g in zip(corner, r)] for corner in (q, s)]
    c = [p[n] - q[n] + r[n] - s[n] for n in (0, 1)]
    cross = lambda f, g: f[0] * g[1] - f[1] * g[0]
    right, down = cross(c, b) / cross(a, b), cross(a, c) / cross(a, b)
    least = min(1, 1 + right, 1 + right + down, 1 + down) / 64

    def step(point):
        slope = right / width, down / height
        w = 1 + slope[0] * (point[0] - x) + slope[1] * (point[1] - y)
        cut = w < least
        if cut:
            back = (least - w) / (slope[0] ** 2 + slope[1] ** 2)
            point, w = (point[0] + back * slope[0], point[1] + back * slope[1]), least
        u, v = (point[0] - x) / width, (point[1] - y) / height
        return tuple((p[n] + u * (q[n] - p[n] + right * q[n]) + v * (s[n] - p[n] + down * s[n])) / w for n in (0, 1)), cut
    return step


def grid(x, y, width, height, columns, rows, *numbers):
    x, y, width, height, *numbers = map(F, (x, y, width, height, *numbers))
    us, vs, controls = numbers[:columns + 1], numbers[columns + 1:columns + rows + 2], numbers[columns + rows + 2:]
    across = 3 * columns + 1

    def locate(breaks, t):
        cell = max([n for n in range(len(breaks) - 1) if breaks[n] <= t], default=0)
        return cell, (t - breaks[cell]) / (breaks[cell + 1] - breaks[cell])

    def step(point):
        i, u = locate(us, (point[0] - x) / width)
        j, v = locate(vs, (point[1] - y) / height)
        at = lambda column, row: controls[2 * (row * across + column):][:2]
        return patch([[at(3 * i + m, 3 * j + n) for m in range(4)] for n in range(4)], u, v), False
    return step


def control_net(rect, us, vs, shift):
    x, y, width, height = rect
    places = lambda breaks: [breaks[0]] + [a + (b - a) * n / 3 for a, b in zip(breaks, breaks[1:]) for n in (1, 2, 3)]
    numbers = []
    for row, v in enumerate(places(vs)):
        for column, u in enumerate(places(us)):
            by = shift(column, row)
            numbers += [round(x + u * width + by[0], 1), round(y + v * height + by[1], 1)]
    return ('grid', *rect, len(us) - 1, len(vs) - 1, *us, *vs, *numbers)


WIDE, TALL = (10, 20, 240, 60), (-30, 5, 40, 180)
AMOUNTS = (-1, -0.4, 0.18, 1)
DISTORTIONS = ((0, 0), (0.5, -0.5), (1, -1), (-0.5, 0), (0, 0.5), (-1, -1), (0, 1), (-0.5, 1))
CORNERS = ((0, 0), (1, 0), (1, 1), (0, 1))
EDGES = ((0.25, 0), (1, 0.625), (0.75, 1), (0, 0.375))
INSIDE = ((0.375, 0.25), (0.5, 0.5), (0.625, 0.875), (0.125, 0.75))
OUTSIDE = ((-0.25, 0.5), (1.25, -0.25), (0.375, -0.5), (0.75, 1.5))


def within(rect, places):
    return [(rect[0] + u * rect[2], rect[1] + v * rect[3]) for u, v in places]


def bends():
    for number in range(len(STYLES)):
        for vertical in (0, 1):
            for case in range(8):
                rect = (WIDE, TALL)[case // 4]
                spread = DISTORTIONS[(case + 3 * number + 5 * vertical) % 8]
                turn = case + case // 4 + number + vertical
                yield [('bend', number + 1, vertical, AMOUNTS[case % 4], *spread, *rect)], within(
                    rect, [EDGES[turn % 4], INSIDE[(turn + 1) % 4], OUTSIDE[(turn + case // 4) % 4], CORNERS[(turn + 2) % 4]])
        yield [('bend', number + 1, number % 2, 0, *DISTORTIONS[1 + number % 7], *TALL)], within(TALL, INSIDE[:2] + OUTSIDE[:2])


def perspectives():
    ring = CORNERS + EDGES + INSIDE + OUTSIDE
    slight = ('perspective', *WIDE, 20, 10, 230, 30, 260, 95, 0, 70)
    turned = ('perspective', *TALL, 100, 0, 110, 60, -90, 45, -70, -5)
    yield [slight], within(WIDE, ring)
    yield [turned], within(TALL, ring)
    yield [('perspective', 0, 0, 50, 40, 0, 0, 100, 0, 100, 80, 0, 40)], [
        (0, 0), (50, 40), (25, 10), (75, -30), (99, 20), (99.21, 20), (99.22, 20), (100, 0), (101, 40), (400, -90), (-300, 15)]
    wall = ('perspective', *WIDE, 0, 0, 3000, -900, 2400, 1500, 0, 60)
    yield [wall], within(WIDE, CORNERS + INSIDE + ((-0.5, 0.5), (1.02, 0.5), (1.04, 0.5), (1.06, 0.5), (1.5, 0), (3, 2)))
    near = ('perspective', *TALL, -400, -700, 500, -650, 30, 170, -20, 175)
    yield [near], within(TALL, CORNERS + INSIDE + ((0.5, 3), (0.5, -0.02), (0.5, -0.05), (0.5, -0.1), (0.5, -0.5), (2, -1)))


def bumpy(column, row):
    n = 7 * row + column
    return (n * n * 5 + n) % 23 - 11, (n * n * 3 + 5 * n) % 19 - 9


GRIDS = (control_net(WIDE, (0, 1), (0, 1), bumpy), control_net(TALL, (0, 0.3, 1), (0, 1), bumpy),
         control_net(WIDE, (0, 0.2, 0.65, 1), (0, 0.55, 1), bumpy),
         ('grid', 0, 0, 100, 80, 2, 1, 0, 0.4, 1, 0, 1, *[number for row in range(4) for column in range(7)
                                                         for number in (30 * min(column, 6 - column), 25 * row + 4 * column)]))


def grids():
    for step in GRIDS:
        rect, columns, rows = step[1:5], *step[5:7]
        us, vs = step[7:8 + columns], step[8 + columns:9 + columns + rows]
        places = [(a + (b - a) * u, c + (d - c) * v) for c, d in zip(vs, vs[1:]) for a, b in zip(us, us[1:]) for u, v in INSIDE[:3]]
        around = [(u, v) for u in (-0.3, 0.45, 1.2) for v in (-0.4, 0.6, 1.3) if (u, v) != (0.45, 0.6)]
        yield [step], within(rect, [*CORNERS, *((u, 0.35) for u in us[1:-1]), *((0.35, v) for v in vs[1:-1]), *places, *around])


def pairs():
    arch = ('bend', 4, 0, 0.18, 0.5, 0, *WIDE)
    twist = ('bend', 15, 1, -0.4, 0, -0.5, *WIDE)
    leaning = ('perspective', *WIDE, 0, 0, 240, 25, 270, 60, -10, 100)
    wall = ('perspective', *WIDE, 0, 0, 800, -200, 700, 500, 0, 60)
    for first, second in ((arch, leaning), (twist, wall), (arch, GRIDS[2]), (GRIDS[2], leaning), (arch, twist)):
        for steps in ([first, second], [second, first]):
            yield steps, within(WIDE, CORNERS + EDGES[:2] + INSIDE + OUTSIDE[:2])


KINDS = {'bend': bend, 'perspective': perspective, 'grid': grid}


def table():
    lines = []
    for source in (bends, perspectives, grids, pairs):
        for steps, points in source():
            lines += ['\t'.join(map(str, step)) for step in steps]
            maps = [KINDS[step[0]](*step[1:]) for step in steps]
            for start in points:
                point, cut = tuple(map(F, start)), False
                for step in maps:
                    point, outside = step(point)
                    cut |= outside
                lines.append('\t'.join([f'{value:g}' if float(f'{value:g}') == value else repr(value) for value in start]
                                       + ['cut'] * cut + [repr(float(value) + 0.0).removesuffix('.0') for value in point]))
    return '\n'.join(lines) + '\n'


if __name__ == '__main__':
    TABLE.write_text(table())
