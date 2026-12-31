import math

import numpy as np

from kit import Svg, paint

rng = np.random.default_rng(11)


def unit(v):
    return v / max(np.hypot(*v), 1e-12)


def turn_left(v):
    return np.array([-v[1], v[0]])


def curve(p, t):
    t = np.asarray(t, float)[..., None]
    u = 1 - t
    return u**3 * p[0] + 3 * u * u * t * p[1] + 3 * u * t * t * p[2] + t**3 * p[3]


def slope(p, t):
    t = np.asarray(t, float)[..., None]
    u = 1 - t
    return 3 * (u * u * (p[1] - p[0]) + 2 * u * t * (p[2] - p[1]) + t * t * (p[3] - p[2]))


def bend(p, t):
    t = np.asarray(t, float)[..., None]
    return 6 * ((1 - t) * (p[2] - 2 * p[1] + p[0]) + t * (p[3] - 2 * p[2] + p[1]))


def spline(p):
    return f'M{p[0][0]:.1f} {p[0][1]:.1f}C' + ' '.join(f'{x:.1f} {y:.1f}' for x, y in p[1:])


def line(points, closed=False):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in points) + ('Z' if closed else '')


def along(points):
    return np.concatenate([[0], np.cumsum(np.hypot(*np.diff(points, axis=0).T))])


def resampled(points, count, closed=False):
    points = np.vstack([points, points[:1]]) if closed else np.asarray(points)
    length = along(points)
    places = np.linspace(0, length[-1], count, endpoint=not closed)
    return np.stack([np.interp(places, length, points[:, axis]) for axis in (0, 1)], 1)


def drift(count, width):
    kernel = np.hanning(width + 2)[1:-1]
    noise = np.convolve(rng.normal(size=count + width - 1), kernel / kernel.sum(), 'valid')
    return noise / np.abs(noise).max()


def least_squares(points, left, right, t):
    first, last = points[0], points[-1]
    u = 1 - t
    a, b = 3 * u * u * t, 3 * u * t * t
    rest = points - np.outer(u**3, first) - np.outer(t**3, last)
    columns, zero = [], np.zeros(len(t))
    for weight, tangent, end in ((a, left, first), (b, right, last)):
        if tangent is None:
            columns += [np.concatenate([weight, zero]), np.concatenate([zero, weight])]
        else:
            rest = rest - np.outer(weight, end)
            columns.append(np.concatenate([weight * tangent[0], weight * tangent[1]]))
    found = list(np.linalg.lstsq(np.stack(columns, 1), rest.T.ravel(), rcond=None)[0])
    handles = []
    for tangent, end in ((left, first), (right, last)):
        if tangent is None:
            handles.append(np.array([found.pop(0), found.pop(0)]))
        else:
            size = found.pop(0)
            if size <= 0:
                return None
            handles.append(end + tangent * size)
    return np.array([first, *handles, last])


def deviation(points, cubic):
    dense = curve(cubic, np.linspace(0, 1, 120))
    return np.hypot(*(points[:, None] - dense[None]).transpose(2, 0, 1)).min(1).max()


def segment(points, left, right, tolerance):
    if len(points) < 4:
        span = np.hypot(*(points[-1] - points[0])) / 3
        ahead, back = left if left is not None else unit(points[1] - points[0]), right if right is not None else unit(points[-2] - points[-1])
        return np.array([points[0], points[0] + ahead * span, points[-1] + back * span, points[-1]])
    t = along(points) / along(points)[-1]
    best, least = None, math.inf
    for _ in range(6):
        cubic = least_squares(points, left, right, t)
        if cubic is None:
            break
        error = deviation(points, cubic)
        if error < least:
            best, least = cubic, error
        if least <= tolerance:
            break
        for _ in range(2):
            away, first, second = curve(cubic, t) - points, slope(cubic, t), bend(cubic, t)
            step = (away * first).sum(1) / np.maximum((first**2).sum(1) + (away * second).sum(1), 1e-9)
            t = np.maximum.accumulate(np.clip(t - step, 0, 1))
    return best if least <= tolerance else None


def farthest(points, start, left, tolerance):
    last, good, step = len(points) - 1, start + 1, 1
    while good < last:
        end = min(good + step, last)
        if segment(points[start:end + 1], left, None, tolerance) is None:
            while end - good > 1:
                middle = (good + end) // 2
                good, end = (middle, end) if segment(points[start:middle + 1], left, None, tolerance) is not None else (good, middle)
            return good
        good, step = end, step * 2
    return last


def fitted(points, tolerance):
    pieces, start, left = [], 0, None
    while start < len(points) - 1:
        longest = farthest(points, start, left, tolerance)
        end, right, best = longest, None, -1
        if longest < len(points) - 1:
            for back in (0, 1, 2, 4, 8):
                stop = longest - back
                incoming = segment(points[start:stop + 1], left, None, tolerance) if stop > start else None
                if incoming is None:
                    continue
                leaving = segment(points[stop:min(stop + longest - start, len(points) - 1) + 1], None, None, tolerance * 4)
                arriving = unit(incoming[3] - incoming[2])
                leaving = arriving if leaving is None else unit(leaving[1] - leaving[0])
                for blend in (0, .25, .5, .75, 1):
                    tangent = unit(leaving * (1 - blend) + arriving * blend)
                    if segment(points[start:stop + 1], left, -tangent, tolerance) is None:
                        continue
                    reach = farthest(points, stop, tangent, tolerance)
                    if reach > best:
                        end, right, best = stop, tangent, reach
        pieces.append(segment(points[start:end + 1], left, None if right is None else -right, tolerance))
        start, left = end, right
    return pieces


def corners(points, reach):
    found = []
    for i in range(1, len(points) - 1):
        gaps = np.hypot(*(points - points[i]).T)
        before, after = np.flatnonzero(gaps[:i] >= reach), i + np.flatnonzero(gaps[i:] >= reach)
        if len(before) and len(after):
            angle = math.acos(np.clip(unit(points[i] - points[before[-1]]) @ unit(points[after[0]] - points[i]), -1, 1))
            found.append((angle, i))
    best = max(found)
    return [best[1]] if best[0] > math.radians(55) else []


def fewest_knots(x, y, tolerance):
    count = len(x)
    steps, previous = [0] + [math.inf] * (count - 1), [0] * count
    for i in range(count):
        low, high = -math.inf, math.inf
        for j in range(i + 1, count):
            run = x[j] - x[i]
            pitch = (y[j] - y[i]) / run
            if low <= pitch <= high and steps[i] + 1 < steps[j]:
                steps[j], previous[j] = steps[i] + 1, i
            low, high = max(low, (y[j] - tolerance - y[i]) / run), min(high, (y[j] + tolerance - y[i]) / run)
    knots = [count - 1]
    while knots[-1]:
        knots.append(previous[knots[-1]])
    return knots[::-1]


def fit():
    s = Svg(880, 330, 'A pen line fitted with cubics',
            'Pen samples along a line with one corner, covered by a few cubic curves that stay inside a narrow band. Beside it, the width of the line along its length, described by a few knots.')
    s.rect(0, 0, 552, 330)
    s.head(20, 34, 'Center line', 'within ½ px')
    drawn = [np.array(p, float) for p in (((46, 236), (96, 70), (196, 60), (232, 162)), ((232, 162), (258, 236), (300, 276), (344, 272)),
                                          ((344, 272), (330, 190), (380, 92), (452, 100)), ((452, 100), (505, 106), (520, 170), (474, 206)))]
    dense = np.vstack([curve(p, np.linspace(0, 1, 90)[1:]) for p in drawn])
    samples = resampled(dense, 62)
    away = np.stack([turn_left(unit(d)) for d in np.gradient(samples, axis=0)])
    samples = samples + away * (drift(len(samples), 3) * 3.4)[:, None]
    tolerance = 5
    cuts = [0, *corners(samples, 8 * tolerance), len(samples) - 1]
    pieces = [piece for a, b in zip(cuts, cuts[1:]) for piece in fitted(samples[a:b + 1], tolerance)]
    for piece in pieces:
        s.path(spline(piece), 'select', width=2 * tolerance)
    for piece in pieces:
        s.path(spline(piece), 'accent', width=2)
    for x, y in samples:
        s.dot(x, y, 2.6, 'hot')
    for x, y in [pieces[0][0], *(piece[3] for piece in pieces)]:
        s.add(f'<rect x="{x - 5.5:.1f}" y="{y - 5.5:.1f}" width="11" height="11" rx="3" {paint("card", "accent")} stroke-width="2.2"/>')
    corner = samples[cuts[1]]
    s.label(corner[0] + 16, corner[1] + 20, 'corner')

    s.rect(572, 0, 308, 330)
    s.head(592, 34, 'Width', 'fewest knots')
    x = np.linspace(604, 850, 32)
    phase = np.linspace(0, 1, 32)
    pressure = np.clip(phase / .22, 0, 1)**.7 * (1 - .42 * np.exp(-((phase - .52) / .13)**2)) * (1 - np.clip((phase - .8) / .2, 0, 1)**1.6 * .92)
    y = 270 - 170 * pressure + drift(32, 3) * 3
    reach = 8
    knots = fewest_knots(x, y, reach)
    for a, b in zip(x, y):
        s.path(f'M{a:.1f} {b - reach:.1f}V{b + reach:.1f}', 'warm', width=4)
    s.path(line([(x[k], y[k]) for k in knots]), 'accent', width=2)
    for a, b in zip(x, y):
        s.dot(a, b, 2.4, 'hot')
    for k in knots:
        s.dot(x[k], y[k], 6, 'accent')
        s.dot(x[k], y[k], 3.4, 'card')
    s.path('M604 296H850', 'pale', width=2)
    s.text(727, 317, 'along the line', 14, anchor='middle')
    s.save('vectors-fit.svg')
    print('fit', len(samples), 'samples', len(pieces), 'cubics', len(knots), 'knots')


def clipped(points, low, high, axis):
    for bound, keep in ((low, 1), (high, -1)):
        kept = []
        for a, b in zip(points, points[1:] + points[:1]):
            ins, outs = keep * (a[axis] - bound) >= 0, keep * (b[axis] - bound) >= 0
            if ins:
                kept.append(a)
            if ins != outs:
                t = (bound - a[axis]) / (b[axis] - a[axis])
                kept.append(tuple(a[k] + (b[k] - a[k]) * t for k in (0, 1)))
        points = kept
        if not points:
            return []
    return points


def polygon_area(points):
    return abs(sum(a[0] * b[1] - b[0] * a[1] for a, b in zip(points, points[1:] + points[:1]))) / 2


def cell_coverage(points, x, y, size):
    piece = clipped(clipped(points, x, x + size, 0), y, y + size, 1)
    return polygon_area(piece) / size**2 if piece else 0


def pieces_in(points, x, y, size):
    found = []
    for a, b in zip(points, points[1:] + points[:1]):
        low, high = 0, 1
        for axis, origin in ((0, x), (1, y)):
            run = b[axis] - a[axis]
            if abs(run) < 1e-9:
                if not origin <= a[axis] <= origin + size:
                    low, high = 1, 0
                continue
            ends = sorted(((origin - a[axis]) / run, (origin + size - a[axis]) / run))
            low, high = max(low, ends[0]), min(high, ends[1])
        if high - low > 1e-6:
            found.append([tuple(a[k] + (b[k] - a[k]) * t for k in (0, 1)) for t in (low, high)])
    return found


def tiles():
    s = Svg(880, 336, 'Path coverage by tile',
            'A closed path over a grid of 16 pixel tiles. Tiles crossed by the edge hold short pieces of it. Tiles inside hold only a winding number. In one tile, the area right of the edge gives each pixel its coverage.')
    s.rect(0, 0, 560, 336)
    s.head(20, 34, '16 px tiles', 'edge pieces or a winding number')
    size, left, top = 50, 30, 60
    cubics = [np.array(p, float) for p in (((92, 186), (92, 70), (228, 60), (300, 92)), ((300, 92), (390, 130), (440, 40), (500, 122)),
                                           ((500, 122), (560, 214), (470, 300), (368, 268)), ((368, 268), (280, 240), (260, 326), (176, 292)),
                                           ((176, 292), (120, 270), (92, 250), (92, 186)))]
    ring = [tuple(p) for cubic in cubics for p in curve(cubic, np.linspace(0, 1, 9))[:-1]]
    chosen = (2, 0)
    for row in range(5):
        for column in range(10):
            x, y = left + column * size, top + row * size
            inner = pieces_in(ring, x, y, size)
            share = cell_coverage(ring, x, y, size)
            tone = 'select' if inner else 'warm' if share > .5 else 'well'
            s.rect(x + 1.5, y + 1.5, size - 3, size - 3, tone, 9)
            if not inner and share > .5:
                s.text(x + size / 2, y + size / 2 + 6, '1', 16, 'ink', 700, 'middle')
            for a, b in inner:
                s.path(line([a, b]), 'accent', width=2.6)
    x, y = left + chosen[0] * size, top + chosen[1] * size
    s.rect(x + 1.5, y + 1.5, size - 3, size - 3, 'none', 9, 'hot', 3)

    s.rect(580, 0, 300, 336)
    s.head(600, 34, 'One tile')
    count, pitch, ox, oy = 16, 15, 610, 56
    zoom = count * pitch / size
    edge = [((a[0] - x) * zoom + ox, (a[1] - y) * zoom + oy) for a in ring]
    runs = {}
    for row in range(count):
        for column in range(count):
            share = cell_coverage(ring, x + column * size / count, y + row * size / count, size / count)
            runs.setdefault(round(share * 12), []).append((ox + column * pitch, oy + row * pitch))
    for level, places in sorted(runs.items()):
        shade = paint('hot') + f' fill-opacity="{level / 12:.2f}"' if level else paint('well')
        s.add(f'<g {shade}>' + ''.join(f'<rect x="{a + .8:g}" y="{b + .8:g}" width="{pitch - 1.6:g}" height="{pitch - 1.6:g}" rx="3"/>' for a, b in places) + '</g>')
    joined = pieces_in(edge, ox, oy, count * pitch)
    for a, b in joined:
        s.path(line([a, b]), 'accent', width=2.6)
    for a, b in joined:
        for px, py in (a, b):
            s.dot(px, py, 3.6, 'accent')
    s.math(730, 321, '*A* = *w* + Σ *a*_{i}', 16, 'middle')
    s.save('vectors-tiles.svg')


def capsule_distance(p, a, b, ra, rb):
    span = b - a
    length = np.hypot(*span)
    u = span / length
    d = p - a
    x, y = d @ u, np.abs(d @ turn_left(u))
    s = (ra - rb) / length
    c = math.sqrt(1 - s * s)
    k = x * c - y * s
    return np.where(k < 0, np.hypot(x, y) - ra, np.where(k > length * c, np.hypot(x - length, y) - rb, x * s + y * c - ra))


def capsule_outline(a, b, ra, rb):
    span = b - a
    length = np.hypot(*span)
    u, s = span / length, (ra - rb) / length
    n = turn_left(u)
    c = math.sqrt(1 - s * s)
    up, down = u * s + n * c, u * s - n * c
    big = int(s > 0)
    return (f'M{a[0] + up[0] * ra:.1f} {a[1] + up[1] * ra:.1f}A{ra} {ra} 0 {big} 1 {a[0] + down[0] * ra:.1f} {a[1] + down[1] * ra:.1f}'
            f'L{b[0] + down[0] * rb:.1f} {b[1] + down[1] * rb:.1f}A{rb} {rb} 0 {1 - big} 1 {b[0] + up[0] * rb:.1f} {b[1] + up[1] * rb:.1f}Z'), up


def strokes():
    s = Svg(880, 300, 'A stroke as tapered capsules',
            'A tapered capsule joins two disks of different radius. The distance from a pixel to its side gives coverage. Three joined capsules cover a grid of pixels, and each pixel keeps the largest coverage.')
    s.rect(0, 0, 430, 300)
    s.head(20, 34, 'Tapered capsule')
    a, b, ra, rb = np.array([130., 184.]), np.array([344., 164.]), 74, 32
    outline, up = capsule_outline(a, b, ra, rb)
    s.path(outline, 'none', 'warm', 0)
    for center, radius in ((a, ra), (b, rb)):
        s.add(f'<circle cx="{center[0]}" cy="{center[1]}" r="{radius}" {paint("none", "hot")} stroke-width="2" stroke-dasharray="2 6" stroke-linecap="round"/>')
    s.path(outline, 'hot', width=2.4)
    s.path(line([a, b]), 'soft', width=2)
    s.path(line([a, a - up * ra]), 'soft', width=2)
    s.path(line([b, b - up * rb]), 'soft', width=2)
    for center in (a, b):
        s.dot(*center, 4.5, 'ink')
    s.math(a[0] + 12, a[1] - 34, '*r*_{a}', 17)
    s.math(b[0] + 8, b[1] - 10, '*r*_{b}', 17)
    s.math(238, 200, '*L*', 17, 'middle')
    middle = a + (b - a) * .56
    s_value = (ra - rb) / np.hypot(*(b - a))
    foot = middle - up * (ra - np.hypot(*(middle - a)) * s_value)
    pixel = foot - up * 44
    s.path(line([foot, pixel]), 'accent', width=2.4)
    s.dot(*pixel, 5.5, 'accent')
    s.math(pixel[0] + 14, pixel[1] + 16, '*d*', 17)

    s.rect(450, 0, 430, 300)
    s.head(470, 34, 'Coverage', '½ − d, largest wins')
    pitch, ox, oy, columns, rows = 13, 470, 54, 30, 17
    path = [(np.array(p, float), r) for p, r in (((4.2, 11.6), 1.1), ((10.4, 5.6), 2.9), ((18.6, 9.4), 3.6), ((27.2, 5.2), .6))]
    grid = np.stack(np.meshgrid(np.arange(columns) + .5, np.arange(rows) + .5), -1)
    cover = np.zeros((rows, columns))
    for (p, r), (q, t) in zip(path, path[1:]):
        cover = np.maximum(cover, np.clip(.5 - capsule_distance(grid, p, q, max(r, .5), max(t, .5)), 0, 1) * min(r + t, 1))
    groups = {}
    for (row, column), value in np.ndenumerate(cover):
        groups.setdefault(round(float(value) * 12), []).append((ox + column * pitch, oy + row * pitch))
    for level, places in sorted(groups.items()):
        shade = paint('hot') + f' fill-opacity="{level / 12:.2f}"' if level else paint('well')
        s.add(f'<g {shade}>' + ''.join(f'<rect x="{x + .7:g}" y="{y + .7:g}" width="{pitch - 1.4:g}" height="{pitch - 1.4:g}" rx="2.6"/>' for x, y in places) + '</g>')
    places = [np.array([ox, oy]) + p * pitch for p, _ in path]
    s.path(line(places), 'ink', width=2)
    for place in places:
        s.dot(*place, 4.5, 'ink')
    s.save('vectors-strokes.svg')


def crossing(a, b, c, d):
    r, q = b - a, d - c
    area = r[0] * q[1] - r[1] * q[0]
    if abs(area) < 1e-9:
        return None
    t = ((c - a)[0] * q[1] - (c - a)[1] * q[0]) / area
    u = ((c - a)[0] * r[1] - (c - a)[1] * r[0]) / area
    return t if -1e-9 <= t <= 1 + 1e-9 and -1e-9 <= u <= 1 + 1e-9 else None


def arrangement(lines):
    links = []
    vertices = []

    def vertex(p):
        for i, q in enumerate(vertices):
            if np.hypot(*(p - q)) < .5:
                return i
        vertices.append(p)
        return len(vertices) - 1

    for i, mine in enumerate(lines):
        stops = [0, len(mine) - 1]
        for j, other in enumerate(lines):
            if i != j:
                for k in range(len(mine) - 1):
                    for m in range(len(other) - 1):
                        t = crossing(mine[k], mine[k + 1], other[m], other[m + 1])
                        if t is not None:
                            stops.append(k + t)
        stops = sorted(set(round(stop, 6) for stop in stops))
        place = lambda t: mine[min(int(t), len(mine) - 2)] + (mine[min(int(t), len(mine) - 2) + 1] - mine[min(int(t), len(mine) - 2)]) * (t - min(int(t), len(mine) - 2))
        for from_, to in zip(stops, stops[1:]):
            if to - from_ < 1e-4:
                continue
            points = [place(from_), *(mine[k] for k in range(math.floor(from_) + 1, math.ceil(to))), place(to)]
            ends = vertex(points[0]), vertex(points[-1])
            if ends[0] != ends[1]:
                links.append((ends, points))
    return vertices, links


def pruned(links):
    live = list(links)
    while True:
        degree = {}
        for ends, _ in live:
            for end in ends:
                degree[end] = degree.get(end, 0) + 1
        kept = [link for link in live if min(degree[end] for end in link[0]) > 1]
        if len(kept) == len(live):
            return kept
        live = kept


def cycles(links):
    halves = [(ends, points) for ends, points in links] + [(ends[::-1], points[::-1]) for ends, points in links]
    count = len(links)
    angle = lambda h: math.atan2(*(halves[h][1][1] - halves[h][1][0])[::-1])
    around = {}
    for h, ((start, _), _) in enumerate(halves):
        around.setdefault(start, []).append(h)
    for fan in around.values():
        fan.sort(key=angle)
    seen, found = set(), []
    for first in range(len(halves)):
        if first in seen:
            continue
        half, points = first, []
        while half not in seen:
            seen.add(half)
            points += halves[half][1][:-1]
            fan = around[halves[half][0][1]]
            half = fan[fan.index((half + count) % (2 * count)) - 1]
        found.append(points)
    return found


def signed(points):
    return sum(a[0] * b[1] - b[0] * a[1] for a, b in zip(points, points[1:] + points[:1])) / 2


def contains(points, p):
    return sum((a[1] > p[1]) != (b[1] > p[1]) and p[0] < a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]) for a, b in zip(points, points[1:] + points[:1])) % 2 == 1


def faces():
    s = Svg(880, 300, 'Finding the area between lines',
            'Five lines cross and one gap is closed by a short seal. Loose ends are dropped. Following the edges around the tapped point gives the outline of the area to fill, with a hole for the ring inside it.')
    drawn = [((18, 66), (90, 34), (190, 40), (262, 74)), ((214, 40), (236, 100), (232, 170), (206, 232)),
             ((250, 196), (170, 232), (110, 214), (74, 206)), ((44, 44), (30, 96), (30, 140), (42, 188)), ((186, 104), (204, 118), (226, 138), (260, 138))]
    lines = [curve(np.array(p, float), np.linspace(0, 1, 40)) for p in drawn]
    circle = np.linspace(0, math.tau, 41)
    ring = np.stack([106 + 24 * np.cos(circle), 128 + 24 * np.sin(circle)], 1)
    ends = lines[3][-1], lines[2][-1]
    seal = np.linspace(*ends, 3)
    vertices, links = arrangement([*lines, seal])
    kept = pruned(links)
    tap = np.array([74., 92.])
    outer = min((c for c in cycles(kept) if signed(c) > 0 and contains(c, tap)), key=signed)
    for index, title in enumerate(('Crossings and seals', 'Loose ends dropped', 'Edges around the tap')):
        x0 = index * 300
        s.rect(x0, 0, 280, 300)
        s.head(x0 + 20, 34, title)
        at = lambda points: [(x + x0, y + 38) for x, y in points]
        if index == 2:
            s.add(f'<path d="{line(at(outer), True)}{line(at(ring[:-1]), True)}" {paint("warm")} fill-rule="evenodd"/>')
        if index:
            for _, points in links if index == 1 else ():
                s.path(line(at(points)), 'pale', width=5)
            for _, points in kept:
                s.path(line(at(points)), 'ink' if index == 1 else 'mid', width=5 if index == 1 else 3)
        else:
            for points in lines:
                s.path(line(at(points)), 'ink', width=5)
        s.path(line(at(ring), True), 'ink' if index < 2 else 'mid', width=5 if index < 2 else 3)
        if index < 2:
            s.path(line(at(seal)), 'accent', width=5)
            used = {end for link in (links if index == 0 else kept) for end in link[0]}
            degree = {v: sum(v in link[0] for link in links) for v in used}
            for v in used:
                if degree[v] > 2 or (index == 0 and min(np.hypot(*(vertices[v] - end)) for end in ends) < 1):
                    s.dot(*at([vertices[v]])[0], 6, 'accent')
                    s.dot(*at([vertices[v]])[0], 3, 'card')
        else:
            smooth = resampled(np.array(outer), 200, True)
            normals = np.stack([turn_left(unit(d)) for d in np.roll(smooth, -3, 0) - np.roll(smooth, 3, 0)])
            inset = smooth + normals * 11
            heading = np.stack([unit(d) for d in np.roll(smooth, -3, 0) - np.roll(smooth, 3, 0)])
            straight = (heading * np.roll(heading, 1, 0)).sum(1) > .985
            bends = np.flatnonzero(~straight)
            for start, stop in zip(bends, np.append(bends[1:], bends[0] + 200)):
                if stop - start > 24:
                    s.path(line(at(inset[np.arange(start + 8, stop - 7) % 200])), 'accent', width=2.6, end='accent')
            s.dot(*at([tap])[0], 7, 'accent')
    s.save('vectors-faces.svg')
    print('faces', len(links), 'links', len(kept), 'kept')


def polyline_distance(samples, points):
    a, b = np.asarray(points), np.roll(points, -1, 0)
    d = b - a
    t = np.clip(((samples[:, None] - a) * d).sum(2) / np.maximum((d * d).sum(1), 1e-12), 0, 1)
    return np.hypot(*(samples[:, None] - a - d * t[..., None]).transpose(2, 0, 1)).min(1)


def rms(samples, points, diagonal):
    return math.sqrt((polyline_distance(samples, points)**2).mean()) / diagonal


def ellipse_fit(samples, diagonal):
    centered = samples - samples.mean(0)
    cxx, cyy, cxy = (centered[:, 0]**2).sum(), (centered[:, 1]**2).sum(), (centered[:, 0] * centered[:, 1]).sum()
    angle = .5 * math.atan2(2 * cxy, cxx - cyy)
    axes = np.array([[math.cos(angle), math.sin(angle)], [-math.sin(angle), math.cos(angle)]])
    spread = centered @ axes.T
    around = np.linspace(0, math.tau, 96, endpoint=False)
    unit_ring = np.stack([np.cos(around), np.sin(around)], 1)
    sizes = [(spread.max(0) - spread.min(0)) / 2, np.sqrt(2 * (spread**2).mean(0))]
    middles = [(spread.max(0) + spread.min(0)) / 2, np.zeros(2)]
    options = [(unit_ring * size + middle) @ axes + samples.mean(0) for size, middle in zip(sizes, middles)]
    return min(((rms(samples, option, diagonal), option) for option in options), key=lambda found: found[0])


def hull(points):
    ordered = sorted(map(tuple, points))
    sides = []
    for pass_ in (ordered, ordered[::-1]):
        side = []
        for p in pass_:
            while len(side) > 1 and (side[-1][0] - side[-2][0]) * (p[1] - side[-2][1]) - (side[-1][1] - side[-2][1]) * (p[0] - side[-2][0]) <= 0:
                side.pop()
            side.append(p)
        sides += side[:-1]
    return np.array(sides)


def boxed(samples, angle, shape, diagonal):
    axes = np.array([[math.cos(angle), math.sin(angle)], [-math.sin(angle), math.cos(angle)]])
    spread = samples @ axes.T
    low, high = spread.min(0), spread.max(0)
    span = shape.max(0) - shape.min(0)
    points = ((shape - shape.min(0)) / span * (high - low) + low) @ axes
    return rms(samples, points, diagonal), points


def rectangle_fit(samples, diagonal):
    corners_ = hull(samples)
    square = np.array([(0, 0), (1, 0), (1, 1), (0, 1)], float)
    angles = [0, *(math.atan2(*(b - a)[::-1]) for a, b in zip(corners_, np.roll(corners_, -1, 0)))]
    return min((boxed(samples, angle, square, diagonal) for angle in angles), key=lambda found: found[0])


def triangle_fit(samples, diagonal):
    around = np.arange(3) * math.tau / 3 - math.pi / 2
    shape = np.stack([np.cos(around), np.sin(around)], 1)
    best = min((boxed(samples, angle, shape, diagonal) + (angle,) for angle in np.arange(24) * math.tau / 72), key=lambda found: found[0])
    span = math.tau / 72
    for _ in range(8):
        best = min([best, *(boxed(samples, best[2] + side * span, shape, diagonal) + (best[2] + side * span,) for side in (-1, 1))], key=lambda found: found[0])
        span /= 2
    return best[:2]


def rdp(points, epsilon):
    if len(points) < 3:
        return list(points)
    a, b = points[0], points[-1]
    d = b - a
    t = np.clip(((points - a) @ d) / max(d @ d, 1e-12), 0, 1)
    away = np.hypot(*(points - a - np.outer(t, d)).T)
    at = int(away.argmax())
    return [a, b] if away[at] <= epsilon else rdp(points[:at + 1], epsilon)[:-1] + rdp(points[at:], epsilon)


def polygon_fit(samples, diagonal):
    far = int(np.hypot(*(samples - samples[0]).T).argmax())
    epsilon = .055 * diagonal
    points = np.array(rdp(samples[:far + 1], epsilon)[:-1] + rdp(np.vstack([samples[far:], samples[:1]]), epsilon)[:-1])
    return rms(samples, points, diagonal), points


def shapes():
    s = Svg(880, 250, 'A held stroke and four fits',
            'One hand drawn closed stroke with an ellipse, a rectangle, a triangle and a polygon fitted to it. The rectangle has the lowest score.')
    turned = lambda p, angle: p @ np.array([[math.cos(angle), math.sin(angle)], [-math.sin(angle), math.cos(angle)]])
    sides = np.array([(-66, -40), (62, -45), (67, 38), (-62, 44), (-66, -34)], float)
    raw = resampled(sides, 90)
    kernel = np.hanning(11)[1:-1]
    padded = np.vstack([raw[:1].repeat(4, 0), raw, raw[-1:].repeat(4, 0)])
    raw = np.stack([np.convolve(padded[:, axis], kernel / kernel.sum(), 'valid') for axis in (0, 1)], 1)
    raw = turned(raw + np.stack([drift(len(raw), 17), drift(len(raw), 17)], 1) * 3.6, math.radians(-12))
    samples = resampled(raw, 72, True)
    diagonal = np.hypot(*(samples.max(0) - samples.min(0)))
    fits = {'Ellipse': (ellipse_fit(samples, diagonal), 1, 0), 'Rectangle': (rectangle_fit(samples, diagonal), .96, 0),
            'Triangle': (triangle_fit(samples, diagonal), .96, 0), 'Polygon': (polygon_fit(samples, diagonal), 1, .018)}
    scores = {name: found[0] * factor + extra for name, (found, factor, extra) in fits.items()}
    winner = min(scores, key=scores.get)
    for index, (name, (found, _, _)) in enumerate(fits.items()):
        x0 = index * 225
        s.rect(x0, 0, 205, 250, 'select' if name == winner else 'card')
        s.head(x0 + 20, 34, name)
        center = np.array([x0 + 102.5, 126]) - (samples.max(0) + samples.min(0)) / 2
        s.path(line(raw + center), 'hot', width=4.5)
        s.path(line(found[1] + center, True), 'accent' if name == winner else 'ink', width=2.2)
        s.text(x0 + 102.5, 230, f'{scores[name]:.3f}', 17, 'ink', 700, 'middle')
    s.save('vectors-shapes.svg')
    print('shapes', scores)


fit()
tiles()
strokes()
faces()
shapes()
